---
slug: phase-asahi-z5
kind: verification
created: 2026-12-01
card: 1440
---

# Z5 of phase asahi: G1, m1n1, U-Boot and a 16K Linux at EL2

The verification report of row Z5 of `DESIGN.md`. The codes are those of
the design. Every number is *measured* on helios on 2026-12-01 at the
commits of the branch `card-1440` that each section names, unless it says
otherwise.

## What the card built

Each part has its mark (S1): E with the guest that exercises it, or D for
a part known from documentation only.

- **E1, the entry at EL2.** `apple-m1` has EL2 with VHE: both core types
  carry `Extensions::EL2` (Z4), `ID_AA64PFR0_EL1` says EL2 and
  `ID_AA64MMFR1_EL1` says VH, and HCR_EL2.E2H reads as one and ignores a
  write. A machine whose CPU model has EL2 starts every CPU at EL2
  (`Virt::start_state`, `State::reset_at_el2`): the first at the entry of
  the boot stage, each secondary at the reset address that the CPU start
  block takes, and the first again after a reset. The physical address
  size stays the M1's 40 bits (Z3, U3). `vmlab-v8.0`, the default of the
  machine, stays at EL1: the CPU that a hypervisor shows its guest (E2).
  E: m1n1 (`Running in EL2` on every core, `HCR_EL2` with E2H and TGE),
  Linux (`CPU: All CPU(s) started at EL2`, a VHE host), U-Boot.
- **E7 on the machine, the timers of EL2.** The physical and the virtual
  timer of EL2 are FIQ sources of each core beside the two guest timers
  and the fast IPI (`EmulatedVcpu::set_hyp_timer_lines`,
  `apple/cpu.rs`). Linux at EL2 takes its timer from them through the
  names of the EL0 timers. E: Linux (`arch_timer` counts on every CPU).
- **A2b, `VM_TMR_FIQ_ENA_EL2`.** Under `apple-m1` the two guest timers
  reach the FIQ line only while their bit is set, bit 0 the virtual and
  bit 1 the physical (W4, `irq-apple-aic.c`). The row starts at the page's
  3, so a kernel at EL1 gets its timer as before, and a start of a core
  puts it back. E: Linux at EL2, which reads the row and clears both bits
  (U2 below). `VM_TMR_LR_EL2`, which the page of W1 does not list, and
  bit 20 of `HACR_EL2`: not built, no guest of this card uses them (D).
- **The 16K kernel (C5, P7).** `scripts/asahi-linux.sh` takes the stage
  `z5`: `tests/asahi/linux-z5.config` over the configuration of G1, with
  the 16K granule in place of 4K, and the initramfs of G1. Of two lines
  for one option the later one wins, as in `merge_config.sh`.
- **U-Boot as payload (M7, P7).** `scripts/asahi-uboot.sh` builds U-Boot
  2025.10 (GitHub's tarball of the tag, pinned by sha256) from
  `apple_m1_defconfig` and appends the tree of the J274 and
  `u-boot-nodtb.bin` gzipped to m1n1, as Asahi installs it. It builds with
  Arm's GNU toolchain that `scripts/guest-toolchains.sh` pins, not with
  clang and ld.lld (F2).
- **Snapshots of the machine.** The machine takes online snapshots on a
  disk marked `vmstate` (a qcow2 disk on virtio-mmio, Z7, which it now
  registers): the CPUs with their level up to EL2 and the two timers of
  EL2 (`SavedCpu::hyp_timers`, absent and off in a snapshot from before),
  which CPUs are on, the counter, and in the registry every device of its
  own as JSON: the AIC, the serial port, both power managers, the
  watchdog, the CPU implementation registers, the frequency and register
  files, the virtio-mmio transports with their devices (registers, the
  pending interrupt, and the device's queue indices), and the Apple
  registers, the pending fast IPIs, `IPI_CR_EL1` and the deferred
  requests of the cores (`CoresSnapshot`). A restore puts the counter
  back first, so the watchdog and the deferred IPIs count on.
- **Reset.** A reset through the watchdog at EL2 runs the boot stage again
  and starts the first CPU at EL2 (Z2 built the reset at EL1).
- **The `ci::hv-gate` recipe of P7.** `hv/scripts/asahi-g1.sh` builds
  m1n1, the 4K and the 16K Linux and U-Boot into `.ci-cache/asahi-g1`,
  and the gate hands them to `s1_apple.rs` with the P4 client: every boot
  of G1 runs there. `docs/agents/hv-gate.md` names what a cache miss
  needs, and `hv-nightly.yml` installs it on its runner (nightly Rust with
  `rust-src` for m1n1, clang, lld, LLVM, dtc, the U-Boot host headers).
  `just asahi-z5` in `hv/` builds the inputs and runs the proofs of the
  row.

## Findings

- **F1. m1n1 at EL2 needs nothing new of the machine.** With the CPU at
  EL2, m1n1 v1.9.9 sets E2H and TGE, prints `Running in EL2` on every
  core, starts the seven secondaries through the CPU start block at EL2,
  and hands Linux the CPUs through the spin table at EL2. No Apple
  register outside the table and no undefined instruction (R1).
- **F2. U-Boot does not link with ld.lld.** U-Boot's linker script for
  armv8 lays `.bss` over `.rela.dyn` as an `OVERLAY` section. ld.lld 23
  places that `.bss` at address 0 (`__bss_start` 0), and the Linux image
  header of `u-boot-nodtb.bin` gives a size (0x80000) smaller than the
  image (626,200 bytes). m1n1 refuses it (`Assertion failed: 'size <=
  kernel->image_size'`, `src/payload.c`) and resets through its
  watchdog, again and again. Built with Arm's GNU toolchain 14.3.rel1 the
  header says 0x105aa0 for 597,576 bytes, and U-Boot runs. The clang
  build of U-Boot also needs `-fintegrated-as`, the C23 prototype warning
  off and the stack protector off, so the design's "clang and ld.lld" of
  P7 holds for m1n1 and Linux and not for U-Boot.
- **F3. U-Boot on the machine of G1.** U-Boot reaches its prompt with
  171 devices, the watchdog serviced every second, and two expected
  misses: `apple_pcie pcie@690000000: Port 0 setup fail: -110` (the PCIe
  host is absent, K8) and `No USB controllers found` (K6). It does not
  touch the NVMe path before its prompt: `bootcmd` would (K5, Z11).
- **F4. The release build of m1n1 v1.9.9 copies the virtio nodes too.**
  `FDT: Adding virtio0 found in ADT` appears with the release build of
  P7: M6's "development build" is not needed at v1.9.9. The test kernel
  of G1 has no virtio driver, so the vmstate disk stays unused by the
  guest.
- **F5. The initramfs of G1 has no `/tmp`.** The load of the snapshot test
  makes it, and writes its counter with a write and a rename, so that a
  read never finds the file empty.

## The proofs of the row

### Seam: Linux at EL2 to the shell at 8 vCPUs, `CurrentEL` and the page size, P6, snapshots

`linux_with_16k_pages_reaches_the_shell_at_el2_on_8_vcpus_and_restores_a_snapshot_under_load`
(`s1_apple.rs`), a release build at `ec6db5a6`, m1n1 v1.9.9 and Linux
6.18.36 with 16K pages on `cpu_model = "apple-m1"` at 8 vCPUs, with a
qcow2 disk on virtio-mmio marked `vmstate`: passed. m1n1 prints `Running
in EL2` on the boot CPU and on each secondary, and Linux

```
[    0.000000] CPU features: detected: Virtualization Host Extensions
[    0.223336] CPU: All CPU(s) started at EL2
asahi init: 8 CPUs online
```

Linux reads `CurrentEL` on each CPU as it starts and prints the result in
that line: the guest's own reading of the level. In the shell the page
size is 16384, `nproc` is 8, and the kernel log has no failed probe. The
shell came after 2.8 s and 12,596,869,438 instructions over the eight
vCPUs (`[1121492767, 1861789548, 1117373289, 2217615195, 1011269782,
1377788887, 2035619616, 1853920354]`), at `23c85a7d`.

P6, `/proc/interrupts` a second apart (the second read): the timer FIQ
counts up on every CPU, now from the physical timer of EL2, the serial IRQ
counts, and the IPIs count on every CPU.

```
           CPU0       CPU1       CPU2       CPU3       CPU4       CPU5       CPU6       CPU7
 36:        601        140        166        115        486        282        149        179  AIC-FIQ   0 Level     arch_timer
 52:         96          0          0          0          0          0          0          0      AIC 66141 Level     235200000.serial
IPI0:         4         15         14          4         10          7         11         10       Rescheduling interrupts
IPI1:       336         56         20         35        130         59         20         18       Function call interrupts
```

The snapshot under load: a loop in the background writes a counter, the
shell writes `before` into a marker, `snapshot_save`, the shell writes
`after`, `snapshot_load`. The marker reads `before`, the counter moves
over a second of `sleep`, which needs the timer, and the shell answers.
Then `reboot -f` resets the machine through the watchdog, and the second
boot has `Running in EL2` and `CPU: All CPU(s) started at EL2` again.

R1: no line of an undefined register or instruction. The only access that
no device decoded is Linux's read of the second serial port
(`0x2_3520_8004`, N27), as in Z2 and Z3.

### The U-Boot prompt

`m1n1_starts_u_boot_which_reaches_its_prompt_at_el2` at `ea5f2ec9`, m1n1
v1.9.9 with U-Boot 2025.10 as its payload on `apple-m1` at 8 vCPUs:
passed. m1n1 at EL2 prepares the tree and vectors to U-Boot, which stops
at its autoboot on the test's key:

```
U-Boot 2025.10 (Dec 01 2026 - 17:20:59 +1000)

Model: Apple Mac mini (M1, 2020)
DRAM:  8 GiB
Core:  171 devices, 18 uclasses, devicetree: board
WDT:   Started watchdog@23d2b0000 with servicing every 1000ms (60s timeout)
...
Hit any key to stop autoboot:  2  0
=> version
U-Boot 2025.10 (Dec 01 2026 - 17:20:59 +1000)

aarch64-none-linux-gnu-gcc (Arm GNU Toolchain 14.3.Rel1 (Build arm-14.174)) 14.3.1 20250623
GNU ld (Arm GNU Toolchain 14.3.Rel1 (Build arm-14.174)) 2.44.0.20250616
```

### The snapshot tests at the seam

`apple_m1_starts_at_el2_restores_a_snapshot_and_resets_through_the_watchdog`
(`s1_apple.rs`) needs no inputs and runs in `just ci::check`: a program of
ours in a Mach-O on `apple-m1` at 2 vCPUs, with a qcow2 disk marked
`vmstate`, prints `apple z5: el=2 e2h=1` from `CurrentEL` and HCR_EL2,
then counts the bytes that arrive on the serial port in a word of RAM.
Three bytes, `snapshot_save`, two bytes, `snapshot_load`, three bytes:
the log ends in `12345456`. An `r` arms the watchdog: the machine resets,
the program prints its banner at EL2 again and counts from 1. Passed at
`59da68ec`. The Linux test above is the snapshot under load.

### Below the seam

At `59da68ec`: `cargo test -p vmlab-hv-vmm --lib apple` 22 passed (with
`apple_m1_starts_its_cpus_at_el2_and_the_bring_up_cpu_at_el1`,
`the_state_of_the_machine_comes_back_from_its_snapshot_sections` and
`vm_tmr_fiq_ena_lets_the_guest_timers_reach_the_fiq_line_under_apple_m1`),
`--lib virt::snapshot` 5 passed (with
`a_cpu_state_at_el2_comes_back_with_the_timers_of_el2`),
`vmlab-hv-devices --lib apple` 25 passed and `--lib virtio::mmio` 9 passed
(with `a_snapshot_brings_back_the_registers_the_interrupt_and_the_queue_indices`).

### Every boot of the stage

`cargo test --release -p vmlab-hv-tests --test s1_apple` with the inputs
of Z1, Z2, Z3 and Z5 (m1n1, the 4K and the 16K Linux, U-Boot and the P4
client) at `11cfb693`, the run that `ci::hv-gate` makes: 9 passed, 0
failed, the Z7 boot skipped for its inputs. The boots of Z2 at EL1 (1, 2
and 8 vCPUs, 2.1 s, 2.2 s and 2.8 s to the shell, the watchdog reboot),
P4 through m1n1's proxy, Z3's feature line under `apple-m1` (now at EL2
with the 4K kernel, 2.8 s), the Linux boot of this card at EL2 with 16K
pages (2.7 s, 13,637,009,456 instructions) and the U-Boot prompt (0.5 s).

### U2 at EL2

From the loud log of the Linux seam at EL2: the 31 registers of Z3, and
`VM_TMR_FIQ_ENA_EL2`, which Linux reads and writes on the boot CPU: 32
registers and 56 first accesses by register and direction. Nothing else of
the 366 rows.

### U8 at EL2

The instructions to the shell at 8 vCPUs at EL2 with 16K pages were 12.6
and 13.6 billion in two runs, against 16.6 to 16.9 billion at EL1 with 4K
pages in Z2, Z3 and the run above. Most of them are the WFE spin of
m1n1's secondaries (Z2 F4), whose length depends on the host. The host
load of the idle guest is that of Z2: Linux's idle CPUs sleep in `WFI`.

## Speed (the bench pin of #1205)

The pin of #1205, `taskset -c 14-15,30-31`, around the Apple boots:
release builds of `next` at `f0216b3f` (the base of this card) and of this
card at `ea5f2ec9`, alternating, three rounds, helios at a load average of
12 to 23 at the start of each row (other cards' jobs ran). The time is from
the start of the process to the shell of the initramfs
(`b1440/boot.py` on helios, the serial log polled every 20 ms). The 4K
kernel is the one of Z2; under `apple-m1` the base runs it at EL1 and this
card at EL2.

| Build | 1 vCPU (s) | 8 vCPUs (s) | 8 vCPUs, `apple-m1`, 4K (s) | 8 vCPUs, `apple-m1`, 16K (s) |
|---|---|---|---|---|
| base | 2.15, 2.11, 2.15 | 21.81, 25.81, 27.10 | 26.85, 26.37, 24.76 | |
| branch | 2.13, 2.11, 2.23 | 22.50, 23.96, 25.11 | 24.46, 23.41, 26.75 | 7.78, 7.52, 7.94 |
| median, base / branch | 2.15 / 2.13 | 25.81 / 23.96 | 26.37 / 24.46 | 7.78 |

The rows of the bring-up CPU do not move beyond the spread of one build:
what the card adds on their path is a test of the model at a CPU's start
and two timer lines that are never driven on a CPU without EL2. Eight
vCPUs on four host CPUs are slow because of the WFE spin of m1n1's
secondaries (Z2 F4). The 16K kernel reaches its shell three times sooner
on the same four host CPUs; this card did not measure why. Unpinned, the
16K boot reaches the shell in 2.8 s (the seam above).

The aarch64 boot row of the bench (`bench/run.py --arch aarch64 --suite
boot --guest debian-13`) did not run, as in Z3: its inputs, the AAVMF pair
of an earlier bench and the template, are not on helios. The card changes
the `virt` path where a CPU starts (the test of the model for EL2) and
where the vCPU drives its timer lines (a test of `None` for the lines of
EL2), not in a loop of the CPU.

## Shared interfaces changed

- `vmlab-hv-tcg-aarch64`: `APPLE_M1_ICESTORM` and `APPLE_M1_FIRESTORM`
  have EL2 (extensions and ID registers).
- `vmlab-hv-devices`: `Snapshot` for `apple::{aic::Aic, uart::S5lUart,
  wdt::Watchdog, pmgr::PowerManager, regfile::RegisterFile,
  regfile::Cpufreq}` and `virtio::mmio::VirtioMmio`;
  `RegisterFile::named`, `Cpufreq::named`.
- `vmlab-hv-vmm`: `EmulatedVcpu::set_hyp_timer_lines`; a CPU model with
  EL2 starts at EL2 in `Virt::start_state`; `SavedCpu` keeps EL2 and the
  timers of EL2; the Apple machine registers its disks and devices for
  snapshots; `apple::cpu::{CoresSnapshot, VM_TMR_FIQ_ENA,
  FIQ_TIMER_HYP_PHYSICAL, FIQ_TIMER_HYP_VIRTUAL}`, `CoreFiq::set_mask`,
  `CoreFiq::mask`, `Cores::save`, `Cores::restore`.

## Open

- The `SMC` trap bit of HID1 and EHID20 (Z3 F2): stored, m1n1 leaves it
  off (D).
- Stage 2 and the traps of a guest hypervisor (E9, N4, Z20).
- U-Boot's `bootcmd` reaches for the NVMe disk, which waits for K5 (Z11).

## Sources read

W1, the Asahi page "System Registers" for `VM_TMR_FIQ_ENA_EL2` and bit 20
of `HACR_EL2`, as the design and Z3 cite it. The bits of
`VM_TMR_FIQ_ENA_EL2` (0 the virtual, 1 the physical guest timer), the
timer that a VHE kernel uses (the physical timer of EL2, through the
names of the EL0 timer), and that Linux clears both bits at EL2 are *from
memory* of W4 (`drivers/irqchip/irq-apple-aic.c`,
`drivers/clocksource/arm_arch_timer.c`), and the boot confirms each: the
loud log has Linux's read and write of the row, and `arch_timer` counts
on every CPU from the timer of EL2. W2, m1n1 v1.9.9 as a running program
(its messages at EL2 and its refusal in `src/payload.c`, named by its
assertion). W6, U-Boot 2025.10: `arch/arm/cpu/armv8/u-boot.lds` and
`arch/arm/include/asm/boot0-linux-kernel-header.h`, for F2. Read for facts,
nothing copied. No Apple file, no Apple device tree, and no file under
QEMU's `target/arm` (D1, X1).
