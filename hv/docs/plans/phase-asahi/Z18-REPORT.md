---
slug: phase-asahi-z18
kind: verification
created: 2026-12-01
card: 1468
---

# Z18 of phase asahi: SPRR and GXF

The verification report of row Z18 of `DESIGN.md`. The codes are those of
the design. Every number is *measured* on helios on 2026-12-01 at the
commits of the branch `card-1468` that each section names, unless it says
otherwise.

## COM1 backpressure (#1586)

Commit `625eafd1b` kept the P4 `readmem` response intact by letting a
blocked COM1 socket hold bytes in the guest UART's transmit FIFO. A client
that stopped reading could then keep the guest waiting on TXBE.

COM1 now drains a 64 KiB host backlog per connection in order, including
on machine polls after the guest stops writing. This covers the complete
4096-byte P4 response even if the client pauses reads for the entire burst.
If the backlog would exceed the limit, COM1 disconnects that client and
logs the number of unsent bytes discarded. A reconnect starts with an
empty backlog. The limit measures bytes and uses no timeout.

The serial log receives every byte independently of the socket, subject to
its existing file retention cap. This follows the console policy of
`virt::Tee` while giving COM1 a queue to absorb socket backpressure.
COM2 keeps UART backpressure as in #1519 because it carries the guest
agent protocol and has no independent log sink.

## What the card built

Each part has its mark (S1): E with the guest that exercises it, or D for
a part known from documentation only.

- **The place.** SPRR and GXF are in the aarch64 core, not in the
  machine's register hook: they change the walk, the exception entry and
  the stack pointer, which the hook cannot reach. `Extensions::GXF` is a
  feature of the CPU model, on both core types of `apple-m1` only
  (`vmlab-hv-tcg-aarch64/src/gxf.rs`). The registers are a struct of the
  state (`State::gxf`) and not rows of the table: the table holds a row
  number in a byte (`COUNT < 255`, 233 rows now), and SPRR and GXF need
  about 27 words. The core answers their 24 encodings before the machine's
  hook, so the machine leaves out of its rows the three of the page of the
  register dumps (`SPRR_CONFIG_EL1`, `GXF_CONFIG_EL1`, `GXF_STATUS_EL1`,
  `gxf::owns`), and the two rows that Z3 added after the page
  (`SPRR_PERM_EL0`, `SPRR_PERM_EL1`) are gone.
- **N21, SPRR.** With bit 0 of `SPRR_CONFIG_EL1` set, the walk takes the
  rights of a leaf from a permission register: AP[2], AP[1], UXN and PXN
  are the index of a field of four bits, whose bits 1 and 0 give the rights
  of the normal level and bits 3 and 2 those of the guarded level, by the
  table of the sixteen values of W1 (`gxf::EL_RIGHTS`, `GL_RIGHTS`). EL0 and
  EL1 have a register each, and on this model with EL2 so do EL2 and the
  EL0 of the regime EL2&0. The SPRR state of the regime is part of the
  MMU's controls (`mmu::Controls::sprr`), so a write of a permission
  register, of the enable bit, or a change of the guarded state drops the
  TLB and the fast TLB as any other change of the controls does. WXN does
  not act while SPRR is on. The bits that a table descriptor on the way
  takes away go into the index as they take away the bits of the leaf
  (ours: no open text says). E by m1n1 (it writes the permissions at boot
  and turns SPRR on around each guarded call). D: the lock bits of
  `SPRR_CONFIG_EL1` (bit 1 keeps the register, bit 4 the EL0 permissions,
  bit 5 those of EL1 and EL2), and the EL0 register of EL2&0.
- **N22, GXF.** With bit 0 of `GXF_CONFIG_EL1` set, `genter` (0x00201420
  with an immediate of five bits) enters the guarded level beside the
  current one, GL1 at EL1 and GL2 at EL2, at its `GXF_ENTER`, and saves in
  the guarded bank the next instruction (ELR), the PSTATE (SPSR), 0 in
  ASPSR (from the normal level) and the immediate in ESR (W1). `gexit`
  (0x00201400) returns to ELR with the PSTATE of SPSR, guarded where ASPSR
  has its bit 0. Each guarded level has its own stack pointer, vector base,
  saved PSTATE, ASPSR, syndrome, return and fault address, thread pointer,
  entry and abort entry. The slot SP_ELx holds the stack pointer of the
  side that runs, and the other waits in `Gxf::sp_aside`: compiled code
  and the block key do not change. `GXF_STATUS_EL1` bit 0 reads the
  guarded state. The `_EL1` and `_GL1` names reach the registers of the
  current level, the `_EL12`, `_EL02` and `_GL12` names those of EL1 and
  GL1 from EL2, as the names of EL1 do under E2H. `AIDR_EL1` has the GXF
  bit (16, m1n1's `AIDR_EL1_GXF`). E by m1n1: the setup of both levels at
  boot, `genter`, `gexit`, the `_EL12` and `_GL12` forms, guarded calls at
  GL2 and GL1.
- **Exceptions while guarded** (D). An exception from a guarded level to
  its own level stays guarded and goes through the guarded bank: VBAR_GL
  plus the usual offset, ASPSR 1. One to a higher level leaves the guarded
  state first. Proven by the image of P2, not by a guest.
- **`at_as1elx`** (0x00201440 with a register, A5b, D): the translation of
  the register's address in the current regime, in the layout of
  `PAR_EL1`, in the same register (W1).
- **Choices of ours** (D), each where no open text that this card read
  says: `genter` masks D, A, I and F and selects SP_ELx, as an exception
  entry does; `genter` while guarded and `gexit` while not are undefined;
  a `gexit` whose SPSR names another level sets PSTATE.IL and stays at the
  level; `ERET` while guarded stays guarded; the abort entry is stored and
  no exception takes it (m1n1 points it at the same handler as the
  synchronous vectors of VBAR_GL); a permission register and a write of
  `GXF_CONFIG_EL1` need SPRR on, the guarded registers need GXF on, and
  `SPRR_CONFIG_EL1`, a read of `GXF_CONFIG_EL1` and `GXF_STATUS_EL1` need
  neither (the page of the dumps reads those three with both off, and
  `GXF_CONFIG_EL1` as read-only there). m1n1 says that `HCR_EL2` is
  written only from GL2 once GXF is on; the model does not enforce it.
- **Snapshots.** A CPU snapshot keeps `State::gxf` as words
  (`SavedCpu::gxf`, empty on a model without GXF). A snapshot of
  `apple-m1` from before this card has other Apple rows and is refused, as
  before for a change of the register set.
- **The CPU of the bring-up** (`vmlab-v8.0`) is unchanged: no GXF bit, and
  the SPRR and GXF encodings stay stored rows of `STORED`.

## The proofs of the row

### P2

Flat images of our own, with no firmware, in `just ci::check`:

- `the_sixteen_values_of_sprr_give_their_rights_at_el1_and_gl1_and_genter_and_gexit_keep_every_bank`
  (`vmlab-hv-vmm/src/apple/cpu/tests.rs`, module `p2::gxf`), on an Icestorm
  and a Firestorm core with the machine's hooks, at EL1 with the MMU on
  over 4K tables that the test writes. The image turns SPRR on, writes
  the permissions, turns the MMU and GXF on, and sets up GL1 through
  `genter`: its stack, VBAR_GL1 and its entry, then `gexit`. For each of
  the sixteen values in the field of the test page it reads, writes and
  calls the page at EL1 and, through `genter`, at GL1, where the entry
  saves SPSR, ASPSR and ELR of GL1 around the probes as m1n1 does. Each
  fault at EL1 goes through VBAR_EL1 and each at GL1 through VBAR_GL1,
  whose handler returns to GL1 with `gexit`. The 96 results are the rights
  of W1's table, and the faults counted by each handler are those that the
  table denies at its level. Then `genter #0x15` reads the guarded bank:
  ESR 0x15, ASPSR 0, `GXF_STATUS_EL1` 1, ELR the word after `genter`, SPSR
  `0x600003c5`, GL1's stack pointer and a written `TPIDR_GL1`; back at EL1
  the status is 0, SP_EL1 is kept and `at_as1elx` of the test page gives
  `0xff00000040020a00`.
- Unit tests in the core (`gxf.rs`, `mmu.rs`):
  `the_sixteen_values_give_the_rights_of_the_table` (the table as W1's
  text writes it), `with_sprr_the_rights_come_from_the_field_of_the_index_of_the_leaf`
  (each of the sixteen indexes from the descriptor bits, at the normal and
  the guarded level, WXN set, and a table that takes writes away),
  `the_names_reach_the_registers_of_the_level_under_their_conditions`,
  `genter_and_gexit_change_the_side_and_its_stack_pointer`,
  `the_state_goes_into_words_and_back`.

Commands on helios at `41dc9b1d`: `cargo test -p vmlab-hv-tcg-aarch64 --lib
gxf` (4 passed), `... --lib sprr` (1 passed), `cargo test -p vmlab-hv-vmm
--lib apple` (30 passed).

### P4 and the seam: m1n1 starts GXF at boot, guarded calls through the proxy

`m1n1_starts_gxf_at_boot_on_apple_m1_and_makes_guarded_calls_through_its_proxy`
in `s1_apple.rs` with `scripts/asahi-proxy-p4.py ... z18`: m1n1 v1.9.9
without a payload on `apple-m1`, one vCPU, runs at EL2. With the GXF bit
in `AIDR_EL1` its `gxf_init` turns SPRR and GXF on, enters GL2 with
`genter`, sets its stack, VBAR_GL1, abort and entry and those of GL1 through
`SP_GL12`, `VBAR_GL12`, `GXF_ABORT_EL12` and `GXF_ENTER_EL12`, leaves with
`gexit` and turns both off. Run at `3566da73` with the inputs of
`hv/scripts/asahi-g1.sh` (built in `b1468/asahi-g1`):

```
ok   AIDR_EL1 has the GXF bit (16)
ok   m1n1 runs at EL2
ok   outside a call: not guarded
ok   outside a call: SPRR and GXF off
ok   a call at GL2 is guarded
ok   a call at GL2 is at EL2
ok   a call at GL2 runs with SPRR and GXF on
ok   GL2 was entered from EL2: ASPSR_GL1 0
ok   VBAR of GL2, set by m1n1 at boot, is in m1n1: 0x800821800
ok   VBAR of GL1, set at boot through VBAR_GL12, is the same: 0x800821800
ok   a call at GL1 is guarded
ok   a call at GL1 is at EL1
ok   a call at GL1 sees its own VBAR through VBAR_GL1
ok   a function at GL2 takes its four arguments: 4321
ok   after the calls: EL2, not guarded, SPRR and GXF off
P4 passed
```

The guarded calls run m1n1's code under the SPRR permissions that it wrote
at boot (`mmu_init_sprr`), the GL2 call through the alias that EL2 runs
code from, with the MMU on. The log of vmlab-hv has no undefined
instruction or register.

### The boots of G1 pass unchanged

All of `s1_apple.rs` at `3566da73` with the inputs of `asahi-g1.sh`
(`cargo test --release -p vmlab-hv-tests --test s1_apple -- --test-threads
1`): 12 passed, 0 failed, in 64 s. Among them the 16K Linux at EL2 on 8
vCPUs to its shell with the snapshot under load (13.15 billion
instructions to the shell, Z5 measured 12.6), U-Boot to its prompt, `perf`
of Z6, the RTKit test coprocessor of Z8, Linux at 1, 2 and 8 vCPUs of Z2
and the core types and feature line of Z3, whose log has no undefined
register or instruction. Each of those boots now runs m1n1's `gxf_init`
first. The virtio boot of Z7 skipped for its inputs, which `asahi-g1.sh`
does not build.

## Findings

- **F1. The rows of the core have no room.** The row table holds a row
  number in a byte, and 233 of 254 are used: SPRR and GXF are a struct of
  the state. Another large register set will meet the same limit.
- **F2. m1n1's GL1 call runs at the physical address.** EL1 runs with its
  MMU off under m1n1 at EL2, so the proxy client calls GL1 code at its
  physical address (its mode `gl1`) and GL2 code through the alias that
  EL2 executes (`gl2`). The first run of the P4 script used the alias for
  GL1 too: an address size fault at GL1, which m1n1's handler skips and
  takes again without end. The script uses the client's own modes.

## Speed (the bench pin of #1205)

The pin of #1205, `taskset -c 14-15,30-31`, around the boot of the 16K
Linux of G1 on `apple-m1`: release builds of `next` at `c6b4a6ce` (the base
of this card) and of this card at `3566da73`, alternating, helios at a
load average of 7.4 to 8.5 (other cards' jobs ran). The time is from the
start of the process to `asahi init: shell` in the serial log, polled every
20 ms (`b1468/boot.py` on helios).

| Build | 1 vCPU (s) | 8 vCPUs (s) | median, 8 vCPUs (s) |
|---|---|---|---|
| base | 2.21, 2.01, 2.09 | 6.38, 6.54, 6.61, 6.46, 6.17 | 6.46 |
| branch | 2.03, 2.03, 2.05 | 6.32, 5.92, 6.65, 5.66, 6.36 | 6.32 |

No row moves beyond the spread of its build. What the card adds on the
paths of a boot without GXF: one compare of an `Option` in `Mmu::sync`,
one test of the model's extensions before the register hook and before an
unknown word, and one test of a flag at an exception entry. The aarch64
boot row of the bench (`bench/run.py --arch aarch64 --suite boot --guest
debian-13`) did not run, as in Z3, Z5 and Z6: its inputs are not on
helios.

## Shared interfaces changed

- `vmlab-hv-tcg-aarch64`: the module `gxf`; `State::gxf`;
  `sysreg::Extensions::GXF` on `APPLE_M1_ICESTORM` and
  `APPLE_M1_FIRESTORM`, whose `AIDR_EL1` is now `1 << 16`;
  `mmu::Controls::sprr`; `exception::enter` takes an exception at a
  guarded level through the guarded bank.
- `vmlab-hv-vmm`: `apple::rows::M1_ROWS` has 364 rows (the two SPRR
  permission rows are gone); `SavedCpu::gxf`.

## Open

- The lock bits, the EL0 register of EL2&0, exceptions while guarded and
  `at_as1elx` are D: no guest of this card uses them.
- m1n1's hypervisor (`hv/`), which writes `HCR_EL2` from GL2 once GXF is
  on, is not run: it needs stage 2 (Z20).

## Sources read

- W1: the Asahi pages "SPRR and GXF" (the index, the table of the sixteen
  values, the registers, the enable bits), "Apple Proprietary
  Instructions" (`genter`, `gexit`, `at_as1elx`) and "System Registers"
  (`AIDR_EL1`), at `91f1406b`.
- W2: m1n1 v1.9.9 (MIT): `src/cpu_regs.h` (the encodings of the `_EL12`,
  `_EL02` and `_GL12` forms, the lock bits, ASPSR, the GXF bit of
  `AIDR_EL1`), `src/gxf.c`, `src/gxf_asm.S`, `src/memory.c`
  (`mmu_init_sprr` and the permissions of its mappings),
  `src/exception.c`, `src/main.c`, `src/utils.c`, `proxyclient/m1n1/
  proxy.py` and `proxyutils.py` (the guarded calls and their modes). Read
  for facts, nothing copied. QEMU has no GXF and was not used (X1, X2).
