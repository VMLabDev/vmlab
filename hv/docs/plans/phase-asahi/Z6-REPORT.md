---
slug: phase-asahi-z6
kind: verification
created: 2026-12-01
card: 1464
---

# Z6 of phase asahi: the Apple PMU

The verification report of row Z6 of `DESIGN.md`. The codes are those of
the design. Every number is *measured* on helios on 2026-12-01 at the
commits of the branch `card-1464` that each section names, unless it says
otherwise.

## What the card built

Each part has its mark (S1): E with the guest that exercises it, or D for
a part known from documentation only.

- **N13, the core PMU of `apple-m1`** (`vmlab-hv-vmm/src/apple/pmu.rs`,
  `Cores` in `apple/cpu.rs`). Each core has the ten counters `PMC0` to
  `PMC9`, 48 bits wide, with `PMCR0` (the enable bits, the interrupt
  enable bits, the interrupt mode, the active bit and bit 20 that stops
  the counters on an interrupt), `PMCR1` (the level bits), `PMESR0` and
  `PMESR1` (the events of counters 2 to 9) and `PMSR` (the overflows).
  The registers stay rows of the table of Z3, so a snapshot keeps them as
  before. E: Linux's `apple_m1_cpu_pmu` driver and `perf`.
- **The counters count instructions** (C8). Counter 0 (cycles), counter 1
  (instructions) and a counter of 2 to 9 on event 0x02 (`CORE_ACTIVE_CYCLE`)
  or 0x8c (`INST_ALL`) count the instructions that the core ran while its
  enable bit and one of its level bits are set. A counter of another event
  stands still (D: no guest of this card counts another event). The level
  bits do not split the count: a counter counts at every level while either
  bit is set (D, a difference that C8 now lists).
- **The overflow as a FIQ** (H5). A counter overflows when its bit 47
  rises, as Linux's driver says of the M1. `PMSR` shows bit 47 of each
  counter: Linux clears an overflow by writing the counter and never
  writes `PMSR`, which the page of W1 lists as read-only. An overflow of a
  counter whose interrupt bit is set, while the mode is not off, sets the
  active bit, and the PMU is a sixth FIQ source of the core, high while
  the mode is FIQ (4) and the active bit is set, as `irq-apple-aic.c`
  checks it. The other modes (PMI, AIC, halt) raise nothing (D).
- **Exact counts.** The CPU core gives the register hook of the machine
  the instructions it has run, the `MRS` or `MSR` included
  (`State::retired`, set in `Cpu::finish` before the trap runs, never in
  compiled code), so a read of a counter is exact to the instruction. The
  vCPU loop gives the machine its instruction count after each slice and
  ends a slice at the count where the next overflow that interrupts is due
  (`InstructionWatch` on `EmulatedVcpu`), and a write that moves that
  count ends the slice that runs (`EmulatedVcpu::slice_end`). So the FIQ
  comes at the block of the overflowing instruction, not up to a slice of
  2^20 instructions later.
- **Snapshots and starts.** A start of a core puts its counters and
  registers back to the page's values. A restore keeps the counters and
  counts on from the instruction count of the restored vCPU.
- **The CPU of the bring-up** (`vmlab-v8.0`) keeps the PMU registers as
  stored rows, as in Z2.
- **P7 for the row.** `hv/scripts/asahi-perf.sh` builds `perf` from the
  tree of the pinned Linux 6.18.36, static, with Arm's GNU toolchain that
  `scripts/guest-toolchains.sh` pins (the one U-Boot uses since Z5, F2):
  helios has no other C library for aarch64. Every optional library is off
  (`NO_LIBELF` and the rest): `perf stat` and `perf record` need none.
  `scripts/asahi-linux.sh` takes the stage `z6`:
  `tests/asahi/linux-z6.config` (`PERF_EVENTS`, `ARM_PMU`,
  `APPLE_M1_CPU_PMU`) over the configurations of Z5, and the initramfs of
  G1 with the static perf in `/bin`. `hv/scripts/asahi-g1.sh` builds them
  for `ci::hv-gate`, which hands them to the seam as
  `VMLAB_HV_TEST_APPLE_Z6_LINUX`. `just asahi-z6` in `hv/` builds the
  inputs and runs the seam.

## The proofs of the row

### P2

Flat images of our own, with no firmware, on one core of each type with
the machine's hooks (`apple/cpu/tests.rs`, module `p2`), in
`just ci::check`:

- `the_core_pmu_counts_the_instructions_of_an_image`: the image enables
  counters 0 to 3, counter 2 on `INST_ALL` and counter 3 on event 0x05,
  runs eight `NOP`s and reads counter 1, 0, 2 and 3 with a store between
  each read. They read 9, 11, 13 and 0, and `PMSR` 0: each counts the
  instructions after the write of `PMCR0` up to and including the `MRS`
  that reads it.
- `a_counter_of_the_core_pmu_overflows_at_bit_47_and_raises_the_fiq`: a
  counter set 16 instructions short of bit 47, with its interrupt on and
  the mode FIQ, runs 20 `NOP`s. `PMSR` reads bit 1, `PMCR0` has the active
  bit, and the FIQ source is high. Linux's handler writes the mode off
  with the active bit clear and the counter: the source drops and `PMSR`
  reads 0.
- `each_documented_register_reads_...` of Z3 now checks the counters:
  48 bits wide, and counters 0 and 1 count from the write of `PMCR1` that
  enables them.

Unit tests at the hook (module `pmu`): the slice ends at the next
overflow and the count after it raises the FIQ, the next overflow after
one is past the wrap of the 48 bits, the other core counts nothing; a
counter stands still while disabled, without a level bit, on another
event, and with bit 20 while the interrupt is active; the counters keep
their values through a snapshot and a start clears them; the CPU of the
bring-up stores the registers.

### The seam: `perf stat` counts and takes an overflow interrupt

`linux_perf_counts_instructions_and_takes_the_overflow_fiq_of_the_apple_pmu`
in `s1_apple.rs`, run on helios with `cargo test --release -p
vmlab-hv-tests --test s1_apple linux_perf` against the inputs of
`asahi-perf.sh` and `asahi-linux.sh ... z6` (commit `c39babe7`, the
model of the card unchanged since `1b96efc9`): the 16K Linux at EL2 on
`apple-m1`, 8 vCPUs.

- The driver probes a PMU of each core type:

  ```
  hw perfevents: enabled with apple_icestorm_pmu PMU driver, 10 (0,000003ff) counters available
  hw perfevents: enabled with apple_firestorm_pmu PMU driver, 10 (0,000003ff) counters available
  ```

- `perf stat -x, -e instructions,cycles` of a shell loop of 1,000 and of
  10,000 rounds:

  ```
  22874048,,apple_firestorm_pmu/instructions/,23774500,67.00,1.00,insn per cycle
  322761,,apple_icestorm_pmu/instructions/,11410083,32.00,1.00,insn per cycle
  22873699,,apple_firestorm_pmu/cycles/,23774500,67.00,,
  322033,,apple_icestorm_pmu/cycles/,11410083,32.00,,

  180550476,,apple_firestorm_pmu/instructions/,85558166,80.00,1.00,insn per cycle
  64340242,,apple_icestorm_pmu/instructions/,21210541,19.00,1.00,insn per cycle
  180550181,,apple_firestorm_pmu/cycles/,85558166,80.00,,
  64339054,,apple_icestorm_pmu/cycles/,21210541,19.00,,
  ```

  23.2 million instructions for 1,000 rounds and 244.9 million for
  10,000; the test asks for more than five times. The two PMUs share the
  events by time (67 and 32 percent), as the task moved between the core
  types. Instructions per cycle is 1.00: C8.
- `perf record -e instructions -c 100000` of the loop of 10,000 rounds
  wrote 1604 samples, and the PMU's line of `/proc/interrupts` counted
  1604 FIQs on the CPU that ran it:

  ```
  [ perf record: Captured and wrote 0.063 MB /perf.data (1604 samples) ]
   54:  0  0  0  0  0  0  0     0  AIC-FIQ   4 Level     arm-pmu
   55:  0  0  0  0  0  0  0  1604  AIC-FIQ   5 Level     arm-pmu
  ```

  One FIQ per sample: each overflow is taken once and cleared by the
  handler.
- The log of vmlab-hv has no undefined register or instruction.

## Findings

- **F1. The kernel at EL2 writes `PMCR1_EL12`** (`S3_1_C15_C7_2`) for the
  guest half of each event's filter (`is_kernel_in_hyp_mode`). The table
  of Z3 has that row from the page, stored, so nothing traps. The model
  counts by `PMCR1` only: the guest half matters to a KVM guest, which
  this machine does not run before Z20.
- **F2. Linux's handler never writes `PMSR`.** It reads the overflows,
  stops the PMU (mode off, active bit clear), writes each overflowed
  counter to its next period with bit 47 clear, and starts it again. So
  `PMSR` as bit 47 of each counter gives Linux what it needs, and an
  overflow is one interrupt.
- **F3. `perf: interrupt took too long (7278 > 2500)`** in the kernel
  log: the kernel times its PMU handler in host time, which the emulator
  stretches, and lowers its highest sample rate. No sample is lost.

## Speed (the bench pin of #1205)

The pin of #1205, `taskset -c 14-15,30-31`, around the boot of the Z6
kernel on `apple-m1`: release builds of `next` at `3ee527f8` (the base of
this card) and of this card at `c39babe7`, alternating, helios at a load
average of 3.4 to 8.0 (other cards' jobs ran). The time is from the start
of the process to `asahi init: shell` in the serial log, polled every
20 ms (`b1464/boot.py` on helios). Rounds 1 to 3 ran both rows, rounds 4
to 9 the row of 8 vCPUs only.

| Build | 1 vCPU (s) | 8 vCPUs (s) | median, 8 vCPUs (s) |
|---|---|---|---|
| base | 2.37, 2.41, 2.39 | 6.28, 6.65, 6.70, 7.84, 7.04, 7.34, 6.62, 6.87, 6.64 | 6.70 |
| branch | 2.37, 2.39, 2.37 | 7.21, 7.73, 6.08, 6.34, 6.38, 7.25, 7.44, 6.95, 7.39 | 7.21 |

The row of 1 vCPU does not move. The row of 8 vCPUs on four host CPUs
spreads over 1.6 s in each build (the WFE spin of m1n1's secondaries, Z2
F4), and the two ranges overlap; the medians differ by 0.5 s, inside that
spread. What the card adds to a boot without perf is a lock of the core's
rows and a test of `None` once per slice of the vCPU, and one store in
`Cpu::finish` before a trap that the loop runs, on no path of compiled
code. The aarch64 boot row of the bench (`bench/run.py --arch aarch64
--suite boot --guest debian-13`) did not run, as in Z3 and Z5: its inputs
are not on helios.

## Shared interfaces changed

- `vmlab-hv-tcg-aarch64`: `State::retired`, the instructions that the CPU
  had run when it asked the register hook, set in `Cpu::finish`.
- `vmlab-hv-vmm`: `vcpu::emulated::InstructionWatch`,
  `EmulatedVcpu::set_instruction_watch`, `EmulatedVcpu::slice_end`;
  `apple::pmu`; `apple::cpu::{FIQ_PMU, PmuWatch, Leave}`,
  `Cores::{set_leave, pmu_deadline, pmu_ran}`.

## Open

- The events other than cycles and instructions, the level filter of
  `PMCR1`, and the PMI, AIC and halt modes of `PMCR0`: D, no guest of this
  card uses them.
- The uncore PMU (`UPMCR0`, `UPMSR`, the `UPMC` counters): stored (A4).

## Sources read

- W4: Linux 6.18's `drivers/perf/apple_m1_cpu_pmu.c`,
  `arch/arm64/include/asm/apple_m1_pmu.h`, `drivers/irqchip/irq-apple-aic.c`,
  `drivers/perf/Kconfig`, `init/Kconfig` (`PERF_EVENTS`) and the `pmu-e`
  and `pmu-p` nodes of `arch/arm64/boot/dts/apple/t8103.dtsi`. Read for
  facts, nothing copied.
- W1: the Asahi page "System Registers" for the same fields, and "System
  Register Dumps" through the table of Z3 (the access of `PMSR`).
