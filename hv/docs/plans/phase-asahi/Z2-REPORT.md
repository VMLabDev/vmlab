---
slug: phase-asahi-z2
kind: verification
created: 2026-11-29
card: 1334
---

# Z2 of phase asahi: the AIC, the FIQ sources, the power manager and the watchdog, to a Linux shell at EL1

The verification report of row Z2 of `DESIGN.md`. The codes are those of
the design. Every number is *measured* on helios on 2026-11-29 and
2026-11-30, at the commits of the branch `card-1334` that each section
names, unless it says otherwise.

## What the card built

Each part has its mark (S1): E with the guest that exercises it, or D for
a part known from documentation only.

- **H4, the AIC (N6).** `vmlab-hv-devices/src/apple/aic.rs`: version 1 at
  `0x2_3b10_0000`, 896 IRQs with a level, a software bit, a mask bit and a
  target mask each, the event register that masks what it reads, two IPIs
  per CPU with their acknowledge and mask, the view at `0x2000` of the CPU
  that accesses it ("who am I", through the thread's CPU number that the
  GIC already uses) and the per-CPU views at `0x5000`. It drives the IRQ
  line of each CPU and nothing else. E: Linux (`irq-apple-aic`, the
  serial IRQ and the event flow), m1n1 (`aic_init`). The AIC IPIs: D on
  this machine, as m1n1 and Linux use the fast IPI on an M1 part.
- **H5, the FIQ sources, and A2a, the fast IPI (N6).**
  `vmlab-hv-vmm/src/apple/cpu.rs`: the FIQ line of each core is high while
  its physical timer, its virtual timer or its fast IPI pending bit is.
  `IPI_RR_LOCAL_EL1`, `IPI_RR_GLOBAL_EL1`, `IPI_SR_EL1` and `IPI_CR_EL1`
  with the four kinds of a request. E: Linux (the timer FIQ on every CPU,
  the fast IPIs of `irq-apple-aic`), m1n1 (its secondaries sleep in WFI
  until a fast IPI, and its FIQ handler takes the timer). The deferred and
  retract kinds: D. A2b is the entry at EL2 (Z5).
- **The CPU of E2.** `vmlab-v8.0` at EL1 with the part number of an M1
  core in `MIDR_EL1` (Icestorm 0x22 for CPUs 0 to 3, Firestorm 0x23 for 4
  to 7, implementer 0x61; variant and revision 1, our value), the affinity
  of the core in `MPIDR_EL1` (`0x0` to `0x3`, `0x10100` to `0x10103`), and
  83 Apple registers as stored rows through the register hook of the
  machine: those that m1n1 v1.9.9 uses outside its hypervisor, its
  per-core setup of both M1 cores included, and those of Linux's AIC and
  PMU drivers (M2). E: m1n1 writes its chicken bits, `CYC_OVRD`,
  `ACC_CFG`, `SIQ_CFG`, the AMX and SPRR registers; Linux writes `PMCR0`
  and `UPMCR0`. The CPU model `apple-m1` with its 364 rows is Z3.
- **H6, the power manager (N7).** `vmlab-hv-devices/src/apple/pmgr.rs`:
  the two blocks of T2 power states, which reach their target at once and
  start active, and the T1 CPU start block at +0x54000 of `pmgr`. A start
  word starts each core that it names at the reset address in its CPU
  implementation registers, at the machine's next poll (within 1 ms). E:
  Linux (`pmgr-pwrstate`, 127 states), m1n1 (the CPU start).
- **H7, the watchdog (N7).** `vmlab-hv-devices/src/apple/wdt.rs`: three
  sets of a 24 MHz counter, a compare value and a control; the second set
  runs with 120 seconds when the boot hands over (W1); a bite resets the
  machine, and the boot stage runs again. E: m1n1 (`wdt_disable`), Linux
  (`apple_wdt` and its restart). The interrupt status and the sets at
  +0x0 and +0x20: D.
- **H8, the CPU implementation registers.** A block per CPU at an address
  of ours (`0x2_1005_0000` and `0x2_1105_0000`, `0x10000` per core, named
  in `cpu-impl-reg` of the ADT); the first word is the reset address. The
  first CPU's is the page of the entry, locked (B5). E: m1n1.
- **H9 and H10, the register files.** The two clusters' frequency control
  (a p-state command that takes effect at once, never busy), the four pin
  controllers and the clock generator. E: m1n1 (cpufreq), Linux
  (`apple-soc-cpufreq`, `pinctrl-apple-gpio`, `clk-apple-nco`).
- **The serial port's interrupt (H3).** IRQ 605 of the AIC: the three
  status bits of the Apple flavour with their enables in `UCON`. E: Linux
  (`samsung_tty`, the console and the shell's input).
- **The machine.** 1 to 8 vCPUs, each with its IRQ line on the AIC, its
  FIQ sources, the register hook and the TLB mailboxes of the others; the
  ADT gains one node per CPU with `reg` and `cpu-impl-reg`, and
  `/arm-io/aic` (`aic,1`), `/arm-io/pmgr` and `/arm-io/wdt`.
- **P7.** `hv/scripts/asahi-linux.sh` builds Linux 6.18.36 (kernel.org,
  sha256 `fbab86c9…c44e`) with clang and ld.lld from `allnoconfig` and the
  configuration of the tests (`tests/asahi/linux-g1.config`: the drivers
  of H3 to H10 only, 4K pages), an initramfs of busybox-static 1.37.0-r20
  of the Alpine pin of the guest assets with an `init` of ours, and
  appends the tree of the J274, the kernel, the initramfs and the command
  line to the m1n1 Mach-O. The x86_64 busybox of the same pin gives the
  build the `bc` that helios lacks. `just asahi-z2` in `hv/` builds both
  and runs the proofs. About 3 minutes for the kernel on helios, nothing
  committed.

## Findings

- **F1. m1n1 stops the Linux tree at the `gpu` alias.** The tree of the
  J274 in Linux 6.18 has `aliases/gpu`, and m1n1 v1.9.9's `dt_set_gpu`
  fails the preparation of the tree ("Failed to prepare FDT!") without an
  ADT `/arm-io/sgx` with the GPU's performance tables, which are Apple
  data (X4). The P7 build deletes the alias from the tree that it appends
  (`fdtput -d /aliases gpu`). A machine with a GPU is out of the design;
  any later stage that boots a distribution's tree meets the same stop.
- **F2. What else m1n1 needs to prepare the Linux tree.** Three ADT
  properties, each a value of ours: `serial-number` and `manufacturer` in
  the root (`dt_set_smbios` stops without them; the manufacturer is
  `vmlab-hv`, so V6 keeps its three Apple strings) and `unique-chip-id` in
  `/chosen` (the USB4 router's UUID). Both values come from the machine's
  name (V5). Every other missing node is a message, as in Z1.
- **F3. m1n1's power manager stays uninitialised.** `pmgr: Error getting
  /arm-io/pmgr ps-regs`: m1n1 needs the `ps-regs` and `devices` tables of
  the ADT to drive power states, and no open text gives their content for
  the T8103. Its CPU start does not need them. So m1n1 exercises the CPU
  start block, not the power states (H6's "E: m1n1 (all states)" holds
  only for the CPU start); Linux exercises the states.
- **F4. The secondaries spin until Linux takes them.** Before it enters
  Linux, m1n1 puts its secondaries in WFE mode, and `WFE` is a `NOP` on
  the emulator: each spins on its spin table entry until Linux writes the
  release address. At 8 vCPUs the seven secondaries ran 1.39 to 2.75
  billion instructions each before Linux's shell (U8 below). The boot is
  not slower for it (2.9 s to the shell), and once Linux runs, its idle
  CPUs sleep in WFI.
- **F5. The secondaries of the proxy start with their MMU off.** A P4
  script must call `mmu_init_secondary` (itself a fast IPI) before it runs
  code at an address of the RX region on a secondary. Not a model issue.
- **F6. The second serial port.** The tree of the J274 enables
  `serial@235208000`, and Linux registers `ttySAC2` there: tier T3 until
  N27 brings the port.
- **F7. The initramfs.** Alpine's busybox-static has no `cttyhack`: the
  `init` gives the shell `ttySAC0` as its controlling terminal itself.

## The proofs of the row

### P3

`cargo test -p vmlab-hv-devices --lib apple`: 25 passed (the AIC: the
hardware IRQ flow and the IPI flow of W1, software bits by number, the
per-CPU view, a reset; the watchdog: the boot handover and m1n1's
disable, Linux's start, ping and stop, the restarts of Linux and m1n1,
the interrupt status, the wrap; the power manager and the CPU start
block; the frequency control; the serial port's interrupt; and the four
serial port tests of Z1).
`cargo test -p vmlab-hv-vmm --lib apple`: 12 passed (the cores: the
identity, the stored rows, the fast IPI in its four kinds, the FIQ line;
the machine: the ADT of Z2, the CPU start block through the bus and the
poll, the watchdog at power-on and the serial IRQ at the AIC; and the
four machine tests of Z1).

### P4: an IPI and a timer FIQ through the proxy

`m1n1_starts_the_cpus_and_takes_a_fast_ipi_and_a_timer_fiq_through_its_proxy`
(`s1_apple.rs`), m1n1 v1.9.9 on 8 vCPUs without a payload, and
`scripts/asahi-proxy-p4.py` with m1n1's client library:

```
ok   CPU 1 started
ok   CPU 2 started
ok   CPU 3 started
ok   CPU 4 started
ok   CPU 5 started
ok   CPU 6 started
ok   CPU 7 started
ok   CPU 1 woke by a fast IPI and read MPIDR_EL1 0x80000001
ok   CPU 2 woke by a fast IPI and read MPIDR_EL1 0x80000002
ok   CPU 3 woke by a fast IPI and read MPIDR_EL1 0x80000003
ok   CPU 4 woke by a fast IPI and read MPIDR_EL1 0x80010100
ok   CPU 5 woke by a fast IPI and read MPIDR_EL1 0x80010101
ok   CPU 6 woke by a fast IPI and read MPIDR_EL1 0x80010102
ok   CPU 7 woke by a fast IPI and read MPIDR_EL1 0x80010103
ok   the boot CPU is an Icestorm: MIDR_EL1 0x611f0221
ok   the timer FIQ was taken and masked: CNTV_CTL_EL0 0x7
P4 passed
```

The serial log has m1n1's `Starting CPU n (0:c:k)... Started.` for each
of the seven, and its FIQ handler's `VIRT timer IRQ, masking`.

### Seam: Linux to the initramfs shell at 1, 2 and 8 vCPUs, P6, and a watchdog reboot

`linux_reaches_the_initramfs_shell_at_1_2_and_8_vcpus_and_a_watchdog_reboot_comes_back`
(`s1_apple.rs`), a release build of vmlab-hv, at commit `58a3558b`. For
each count, m1n1 starts the secondaries (`Starting CPU n`), prepares the
tree (`FDT: CPU n MPIDR=... release-addr=...`, or `CPU n is not alive,
disabling` for the CPUs that the machine lacks), and Linux prints `CPU:
All CPU(s) started at EL1`, `irq_apple_aic: Using Fast IPIs`,
`irq_apple_aic: Initialized with 896/1024 IRQs * 1/1 die(s), 7 FIQs, 32
vIPIs`, `arch_timer: cp15 timer running at 24.00MHz (virt)` and
`ttySAC0 ... is a APPLE S5L`; the `init` prints `asahi init: N CPUs
online` and the test types into the shell.

| vCPUs | The shell after (wall) | Instructions to the shell | Host load of the idle guest |
|---|---|---|---|
| 1 | 2.1 s | 1,485,714,346 | 0 % of one host CPU |
| 2 | 2.3 s | 2,957,704,370 | 0 % |
| 8 | 2.9 s | 16,873,231,428 | 1 % |

The instructions are those that each vCPU logs when the test pauses the
machine at the shell; the load is the CPU time of the process over 5
seconds at the idle shell. A run at `ebdd6e3b` gave the same within 9 %.

P6, `/proc/interrupts` at 8 vCPUs, read twice a second apart (the second
read below): the timer FIQ counts up on every CPU, the serial IRQ counts
up, and the IPIs have counts on every CPU.

```
           CPU0       CPU1       CPU2       CPU3       CPU4       CPU5       CPU6       CPU7
 34:        152        469        129        114        507        211        113        130  AIC-FIQ   1 Level     arch_timer
 49:         51          0          0          0          0          0          0          0      AIC 66141 Level     235200000.serial
IPI0:         6         14         10          4          8          8         10         11       Rescheduling interrupts
IPI1:       229        132         28         37        134         49         21         15       Function call interrupts
```

The kernel log has no failed probe. At 1 vCPU, `reboot -f` in the shell
restarts through `apple_wdt`; the machine logs `apple: the watchdog bit:
the machine resets`, the boot stage runs again, and the serial log has
m1n1's banner and the shell a second time.

R1: neither m1n1 nor Linux took an Undefined exception for a system
register at any count, and the only access that no device decoded was a
read of `0x2_3520_8004`: Linux probes the second serial port (`ttySAC2`),
which the J274's tree enables and which is N27's (it reads 0 there, and
the probe passes).

Result of `just asahi-z2` at `58a3558b`: 4 passed (with the two Z1
tests), 0 failed.

### U8

The instruction counts and the host load are in the table above. The
host load of an idle guest is low because Linux's idle CPUs sleep in
`WFI` until their timer FIQ; the instructions of the 8-vCPU boot are
mostly the WFE spin of F4.

## Speed (the bench pin of #1205)

The aarch64 boot row, `bench/run.py --backend vmlab-hv --arch aarch64
--vcpus 1 --suite boot --guest debian-13 --repeats 3` (the bench picks the
pin: `14-15,30-31`), release builds of `next` at `6f796087` (the base of
this card) and of this card at `ebdd6e3b`, the AAVMF pair that an
earlier bench on helios built (`co/card-1211-bench/guest/dist/firmware`), on helios on 2026-11-30, alternating:

| Round | Build | Boot to agent ready (s) | Median | Boot MIPS (median) | Load average at the start |
|---|---|---|---|---|---|
| 1 | base | 41.11, 49.51, 85.15 | 49.51 | 363 | 8.3 |
| 1 | branch | 42.42, 36.56, 44.28 | 42.42 | 428 | 18.2 |
| 2 | base | 66.93, then a guest that stopped at 137 s of its boot and never answered (the bench's deadline of 1800 s) | | 271 | 13.0 |
| 2 | branch | 30.81, 32.86, 33.30 | 32.86 | 545 | 5.7 |
| 3 | base | 30.95, 32.58, 32.37 | 32.37 | 559 | 7.5 |

Round 1 ran beside this card's `just ci::check`. In the quiet rounds the
two builds boot in the same time (32.37 s and 32.86 s). The card changes
the `virt` path only by two tests of `apple` (the identity at a CPU's
start and the poll), so the row is not expected to move. The stopped
guest of the base build is not of this card: its serial log ends after
AppArmor's profiles, with the CPU running; it is named here and was not
chased. The bench needed `VMLAB_HV_TEST_VM_LIMIT=8` beside four VMs of
other cards on helios. The eight rows of the four complete runs are in
`hv/bench/history/aarch64.jsonl`, with the commit of each build filled in:
the bench ran in an exported tree, which has no commit of its own.

## Shared interfaces changed

- `vmlab-hv-devices`: `gic::current_cpu` is public (the AIC's per-CPU
  view uses the CPU number that the vCPU thread sets); `S5lUart::set_irq`
  and its interrupt; the new modules `apple::aic`, `apple::pmgr`,
  `apple::regfile` and `apple::wdt`.
- `vmlab-hv-vmm`: `Virt::start_cpu` (the CPU start block), the identity
  of an M1 core in `Virt::start_state` on an Apple machine, and
  `apple::Peripherals::poll` returns the machine's events.

## Open

- The PMU interrupt is no FIQ source before Z6, `VM_TMR_FIQ_ENA_EL2` and
  the EL2 timers wait for Z5, and the 364 rows of A1 for Z3.
- A stop of a running core through the CPU start block is not modelled:
  no guest of this card stops a core.
- No snapshot of the machine yet (Z5).

## Sources read

W1: the Asahi pages "Apple Interrupt Controller (AIC)", "Watchdog Timer
(WDT)", "System Registers" and "System Register Dumps" (at `91f1406b`).
W2, m1n1 v1.9.9 (MIT): `src/aic.c`, `src/smp.c`, `src/wdt.c`,
`src/pmgr.c`, `src/cpufreq.c`, `src/kboot.c`, `src/kboot_gpu.c`,
`src/payload.c`, `src/chickens.c`, `src/chickens/icestorm.c`,
`src/cpu_regs.h`, `src/midr.h`, `src/memory.c`, `src/exception.c`,
`src/utils.c`, `src/main.c`, `rust/src/usb4.rs` and
`proxyclient/m1n1/proxy.py`, `proxyutils.py`. W4, Linux at `7cd8495c`:
`drivers/irqchip/irq-apple-aic.c`, `drivers/pmdomain/apple/pmgr-pwrstate.c`,
`drivers/watchdog/apple_wdt.c`, `drivers/tty/serial/samsung_tty.c`,
`include/linux/serial_s3c.h`, `drivers/cpufreq/apple-soc-cpufreq.c`,
the Kconfig files of those drivers, and `t8103.dtsi`, `t8103-jxxx.dtsi`,
`t8103-j274.dts` and `t8103-pmgr.dtsi`. Read for facts, nothing copied.
No Apple file, no Apple device tree, and no file under QEMU's
`target/arm` (D1, X1).
