---
slug: phase-raspi-rc1
kind: verification
created: 2026-11-28
card: 1250
---

# RC1 of phase raspi: the Pi 4B machine to a kernel log on the serial console

The verification report of row RC1 of `DESIGN.md`. The codes are those of
the design. Every number is *measured* on helios (QEMU 11.1.3) on
2026-11-28, with the inputs pinned below, unless it says otherwise.

## What the card built

- **RG1 for the 4B.** `Machine::Raspi(RaspiBoard::Pi4b)` in
  `vmlab-hv-proto`, and `vmlab-hv-vmm/src/raspi.rs`: the map of RD2, the
  GIC-400 at `0xff84_1000` and `0xff84_2000`, the generic timer on PPIs 14
  and 11, the PL011 at `0xfe20_1000` (com1, the console), the aux block
  and mini UART at `0xfe21_5000` (com2), the system timer, the mailbox,
  the power manager and watchdog, the RNG200, and the T2 files `cprman`,
  GPIO, DMA, the radio's SDHCI, the AVS monitor and the ARM-local block.
  Every other address from `0xfc00_0000` to 4 GiB reads 0 and logs its
  first access per page (T3). RAM is 1, 2, 4 or 8 GiB (Q6), from 0 to the
  peripherals and again from 4 GiB. The machine is a `Virt` with a board
  of its own: `virt.rs` makes its RTC, GED, fw_cfg and PCI bridge optional
  and lets a board bring its peripherals, its counter frequency and a spin
  table.
- **The CPU (RK1, RK2).** `CORTEX_A72` in `sysreg.rs`: QEMU's `MIDR_EL1`
  `0x410f_d083`, `REVIDR_EL1`, `CTR_EL0` `0x8444_c004`, the cache geometry
  and 44 bits of physical address, measured with `just tcg-a64-sysprobe`
  (`cpu=cortex-a72,pmu=off`, now an argument of the recipe) into
  `tests/qemu-cortex-a72-sysregs.txt`, and the features of the 3d CPU.
  The test `the_cortex_a72_is_qemus_outside_what_the_emulator_leaves_out`
  holds every remaining difference to the allow-list of the 3d CPU (EL2,
  EL3, AArch32, the PMU, the 64K granule, big-endian). `QEMU_CORTEX_A72`
  puts those values back for the lockstep. The kernel is entered at EL1.
- **The mailbox (RD1 without the framebuffer).** `bcm2835/mailbox.rs` and
  `bcm2835/property.rs`: identity, memory, the clocks of a Pi 4B, power,
  domains, the firmware GPIO expander, voltages, temperatures, throttled,
  OTP rows, the command line, the DMA mask, `NOTIFY_XHCI_RESET`,
  `NOTIFY_REBOOT`, and `VCHIQ_INIT` failing. An unknown tag is not
  processed and logged. Until RC4 the number of displays is 0: unanswered,
  `bcm2708_fb` took its own uninitialised word as the count and registered
  three framebuffers over buffers that were never allocated.
- **RK5.** The machine writes the counter frequency into `CNTFRQ_EL0` at
  each start: 54 MHz on the 4B. QEMU's `raspi4b` reads 62.5 MHz; the tree
  of the board names no frequency.
- **RK6.** The secondary CPUs start in a stub of ours at address 0 (six
  instructions, `raspi.rs` `STUB_CODE`), which reads the release address
  `0xd8 + 8 n` and jumps there. The wait before it is the machine's: a CPU
  stays parked until its release address is not 0, because `WFE` is a `NOP`
  on the emulator. With the stub spinning, the S1 boot took 37 s and the
  three waiting CPUs ran 17.8 to 21.9 billion instructions; parked, 15 s.
- **RF8.** `Boot::Kernel` has a `dtb` (optional, refused by every other
  machine). A raspi boot loads the gzip or plain arm64 image at
  `0x20_0000` and the tree at `0x0800_0000`, where QEMU's `raspi4b` loads
  them, and edits nothing; a command line or an initrd beside a tree is
  refused, a 32-bit kernel too.
- **RF9 early.** A full reset through `PM_RSTC` resets the machine in place
  when the watchdog runs out (10 ticks for the kernel's restart), and the
  halt partition 63 in `PM_RSTS` makes it a power-off. RC3 adds the firmware
  stage that runs again at the reset.
- Snapshots of a raspi machine are refused until RC7 (RG7).

## Sources read

RS3 (the device tree `bcm2711-rpi-4-b.dtb` of `raspberrypi/firmware` at
`46c2fa49`, as data), RS6 (QEMU's `raspi4b` over qtest, its guest log, its
mailbox trace and its monitor), RS7 (QEMU's `hw/char/bcm2835_aux.c`,
`hw/misc/bcm2835_mbox.c`, `hw/misc/bcm2835_powermgt.c` and
`hw/timer/bcm2835_systmr.c`, v10.1.0, read and not copied). RS1 was used
from memory in RC1. No file under `target/arm` was read (X1).

### RNG200 register audit (#1564)

The [BCM2711 device tree](https://github.com/torvalds/linux/blob/master/arch/arm/boot/dts/broadcom/bcm2711.dtsi)
maps the 0x28-byte RNG200 window at bus address `0x7e104000`, translated to
`0xfe104000`, and declares no IRQ. The
[Linux iproc-rng200 driver](https://github.com/torvalds/linux/blob/master/drivers/char/hw_random/iproc-rng200.c)
confirms the following register interface.

| Offset | Register | Source and model behavior |
|---|---|---|
| `0x00` | Control | Linux updates bits 12:0, setting the field to 1 to enable and 0 to disable. The model preserves the upper control field across this update. |
| `0x04`, `0x08` | RNG and RBG resets | Linux sets and clears bit 0 with read-modify-write accesses. The model holds the asserted bits and suppresses output while either is set. |
| `0x0c`, `0x10` | Bit count and threshold | Model fields retained from RC1. Linux does not access them. |
| `0x14` | Unassigned | Linux does not access this offset. The model reads zero and ignores writes. |
| `0x18` | Interrupt status | Write one to clear. Linux names bits 31 (lockout), 17 (startup), 5 (NIST failure) and 0 (total-bit threshold). The model latches startup and threshold events and supplies host random words without emulating hardware health failures. |
| `0x1c` | Interrupt enable | Linux does not access this offset. The model keeps enables for the four named status bits, with no IRQ output. |
| `0x20`, `0x24` | FIFO data and count | Linux reads a word at 0x20 when the low byte at 0x24 is positive. The model retains its FIFO threshold field in bits 15:8. |

The two Linux sources do not specify silicon reset values, FIFO depth,
or warm-up timing. The model uses zero reset values and a host-backed
16-word FIFO that is immediately ready once enabled.
`linux_probe_reads_host_words_and_can_restart_the_generator` checks the
reset reads, probe enable, first FIFO read and Linux's restart sequence
through MMIO. The Pi 4B S1 boot requires
`iproc-rng200 fe104000.rng: hwrng registered` in the serial log.

## The proofs of the row

### S1: the kernel of Raspberry Pi OS to "no root device"

`just raspi-s1` (hv/) fetches `kernel8.img` (sha256 `9ccb77e6…4138fe`) and
`bcm2711-rpi-4-b.dtb` (`9b572c00…41d8fb`) of `raspberrypi/firmware` at
`46c2fa49622d28b4d48f2c536f9693831b824f8f`, dumps the tree that QEMU's
`raspi4b` hands that kernel with the command line `console=ttyAMA0,115200
earlycon=pl011,mmio32,0xfe201000 ignore_loglevel`, and runs
`vmlab-hv-tests/tests/s1_raspi.rs`: `vmlab-hv` boots the kernel on the Pi 4B
with 4 vCPUs and 2 GiB, and the test reads the serial log and stops the
machine with `quit` on the control socket.

Result: 1 passed, 15.0 s and 23.7 s in two runs (a debug build of
`vmlab-hv`). The log of the kernel 6.18.65-v8+ goes from `Booting Linux on
physical CPU 0x0000000000 [0x410fd083]` through `arch_timer: cp15 timer
running at 54.00MHz (virt)`, `smp: Brought up 1 node, 4 CPUs`, `CPU: All
CPU(s) started at EL1`, `raspberrypi-firmware soc:firmware: Attached to
firmware from 2026-11-25T18:45:15, variant start`, to `Kernel panic - not
syncing: VFS: Unable to mount root fs on unknown-block(0,0)`.

Beside QEMU's log of the same boot, the expected differences: our firmware
GPIO expander answers, so `leds-gpio` and the SD regulators probe where
QEMU's fail with -5; `bcm2835_vchiq` fails at `VCHIQ_INIT` as designed; the
PMU is absent (RK2); the mini UART's 8250 port fails with -EINVAL on both,
as no clock gives it a rate in this tree (the firmware stage, RC3, enables
the agent's UART, RF6); `bcm2835-power` finds no ASB on both (T3).

### RO1: register answers against QEMU

`just raspi-oracle` (`scripts/raspi-devices-oracle.py`) recorded QEMU's
`raspi4b` over qtest into `docs/hwref/raspi4b-devices-oracle.json`: six
runs, 2,522 steps (systimer 70, mailbox 273 with 18 property tags, pm 18,
aux 49, gpio 58, cprman 2,054). `bcm2835/oracle.rs` replays every step on
our models inside `just ci::check`: all six pass. The `cprman` and GPIO
power-on values are QEMU's; `PM_RSTC` and `PM_RSTS` read QEMU's `0x102` and
`0x1000` at power-on. Nine reads may differ, all values of mailbox tags,
each with its reason in `ALLOWED`: the firmware date, the power state that
QEMU neither keeps nor reports, the clock rates and temperatures of a real
Pi 4B against QEMU's, and the DMA mask of the board's tree.

QEMU reported no GIC edge for these devices over `irq_intercept_in`, so the
interrupt lines are proved by the unit tests of each device and by the S1
boot (the mailbox driver waits on its interrupt).

The T2 DMA and SDHCI files and the RNG200 have no replay: QEMU models the
first two as full devices, and has no RNG200. The aux run reads `LCR`,
`MCR`, scratch and baud at reset only, where QEMU (which keeps none of
them) and the board agree.

### RO2: boot lockstep against QEMU

`just raspi-lockstep` runs `a64_boot_lockstep` with `--raspi-kernel`: QEMU's
`raspi4b` held at EL1 with no PMU (`-global cortex-a72-arm-cpu.has_el2=off
-global cortex-a72-arm-cpu.pmu=off`) is the leader, and our Pi 4B machine
with one vCPU, QEMU's tree, `QEMU_CORTEX_A72` and QEMU's 62.5 MHz counter
follows from the kernel entry. The tree has one CPU node (the recipe
removes the others with `fdtput`): the stream is CPU 0's, and the kernel
releases every CPU of the tree from the spin table even with `maxcpus=1`.
The follower takes from the stream what the leader's devices wrote into RAM
(the plugin's `reads=all`, as K4 of 3e does for a disk): the answers of the
mailbox, whose values differ by design (RO1). The two runs meet at the
kernel's first instruction: the leader's stub runs 6 instructions to it, and
of the compared registers only X4 differs there (the stub's branch register,
which the boot protocol leaves open); our CPU takes it.

Four runs, each a finding:

1. With `maxcpus=1` and four CPUs in the tree: 97,441,616 instructions in
   step, then the stream carried the registers of the leader's CPU 1 at the
   holding pen (`pc 0x15c60d8`, `x5 0xd8`, `x6 1`): the kernel had released
   it. Hence the tree with one CPU.
2. One CPU, no RAM adoption: 121,983,856 instructions in step, past the
   mailbox's attach; the first difference is an `LDP` from a property
   buffer, X7 our firmware revision `0x6b072cbb` against QEMU's `0x548e1`,
   the designed difference of RO1. Hence the adoption.
3. One CPU with adoption: in step past the mailbox, through `bcm2835-mbox
   fe00b880.mailbox: mailbox enabled`, the firmware's attach and the
   initcalls to `clocksource: Switched to clocksource arch_sys_counter`,
   then on without a CPU difference for at least 1,275,068,416
   instructions, when the run was stopped to end the card (0.5 million
   instructions a second). Both serial logs were identical, 8,162 bytes;
   the leader's guest had written no further line in the last 1.1 billion
   instructions. The run was stopped inside a quiet stretch of the boot
   that is about 1.36 billion instructions long (run 4). The lead
   accepted RO2 to there for RC1, and card #1270 ran it on.
4. Card #1270, the same run, not stopped: it ends at the end point of RO2,
   the first read of a device that this machine lacks, after 1,564,001,535
   instructions in 2,820 s (0.55 million a second), with 0 CPU
   differences. The read is of `0xfe00a020`, in the ASB block of the power
   manager (the `asb` range of `watchdog@7e100000`), which the kernel reads
   after `bcm2835-wdt bcm2835-wdt: Broadcom BCM2835 watchdog timer`. Both
   serial logs are identical, 15,207 bytes. The leader took 454
   interrupts, 410 of them where our controller did not have one pending
   (the stream leads interrupts); 7,236 counter reads and 82 RAM loads
   (1,312 bytes, the mailbox) were taken from the leader. The device
   findings are the two of the GIC (`GICD_TYPER`'s `CPUNumber` above, and
   `GICC_IAR` read where the stream took the interrupt and our controller
   had none pending), and the ID registers of the allow-list below.

The quiet stretch is not caused by the plugin. QEMU's own boot of the same
one-CPU tree with the same `-icount shift=0,sleep=off` and no plugin also
writes no line from `[0.052497] clocksource: Switched to clocksource
arch_sys_counter` to `[1.416758] NET: Registered PF_INET protocol family`,
and a run with the plugin at its smallest (`vectors=off`, no reads) and the
FIFO drained by `cat` stops at the same 8,162 bytes. The CPU is busy all
that time: samples of its registers through the monitor are in one loop
that walks the print formats of the trace events, character by character,
with its quote and backslash handling (`X19` pointed at text such as
`{ NFS4ERR_PNFS_IO_HOLE, "PNFS_IO_HOLE" }` and `{ 36, "ENAMETOOLONG" }`):
the kernel's rewrite of the enum names in those formats. With one CPU in
the tree it runs on CPU 0. That is the likely reason why RU3 counts only
193 million instructions on CPU 0 to the root panic on the four vCPUs of
S1, where the work can run on another CPU, while the one-CPU leader runs
more than 1.5 billion to the end point of RO2. This was not measured.

Before these, a run stopped after 8,883,321 instructions and 279 bytes of
log: the harness emptied the leader's serial socket only between two
instructions, so a full socket held QEMU in the middle of a write while the
follower waited for its next record. A thread now empties it.

Device findings of the lockstep: `GICD_TYPER` of QEMU's `raspi4b` says 224
interrupt IDs, so our GIC of the 4B has 192 SPIs (it had 256); its
`CPUNumber` differs by the count of vCPUs of the follower. The ID registers
that differ from the leader are those of QEMU's EL3 (`ID_AA64PFR0_EL1`
`0x2022`) and of its AArch32 debug (`ID_PFR1_EL1`, `ID_DFR0_EL1`), which the
kernel reads and does not act on at EL1.

## Measurements

- **RU5, the mailbox tags.** The Raspberry Pi OS kernel sends on QEMU's
  `raspi4b` (trace event `bcm2835_mbox_property`): 0x1, 0x2, 0x3, 0x10006,
  0x10007, 0x30002, 0x30004, 0x30007, 0x30030, 0x30043 (16 times),
  0x30046, 0x38001, and the framebuffer tags 0x40001, 0x40008, 0x40013,
  0x40014, 0x48003, 0x48004, 0x48005, 0x48008, 0x48009, 0x48013, and
  0x48010 (`VCHIQ_INIT`). Every non-framebuffer tag of that list is
  answered by `property.rs`. On our machine, where the GPIO expander
  answers, the kernel goes on to the tags of the regulators and LEDs, and
  the tags that stay unprocessed in the S1 log are the framebuffer ones:
  0x40001, 0x40014, 0x48003, 0x48004, 0x48005, 0x48008, 0x48009, 0x48013.
  Ubuntu's image is not measured here: no Ubuntu image was fetched (RC3
  reads both images).
- **RU3, the instruction count.** To the root panic, CPU 0 of our machine
  ran 193 million instructions (`VMLAB_HV_BOOT_INSTRUCTIONS`), in 15 s with
  a debug build. On QEMU's `raspi4b` at EL1 with `-icount shift=0,sleep=off`
  the panic comes at 1.511 s of the instruction clock: at most 1.51 billion
  instructions of its four CPUs, idle warps included. The counting plugin
  of 3d (`measure/a64trace.c`) was not built for this card, and QEMU's own
  `libinsn` is not installed on helios. The count to agent ready needs the SD card (RC2)
  and the firmware stage (RC3); RC9 sets the time limit of RO4 from it.
- **Speed (the bench pin of #1205).** The aarch64 boot row (`bench/run.py
  --backend vmlab-hv --arch aarch64 --vcpus 1 --suite boot --guest
  debian-13 --repeats 3`, release build, pin `14-15,30-31`, governor
  `performance`), before on `b784e5ff` (`next`) and after on `77abb490`
  (this card merged with it), one after the other on helios with the same
  AAVMF pair (`VMLAB_HV_FIRMWARE_DIR_AARCH64`, `guest/fetch-firmware.sh
  aarch64`). The four rows are in `hv/bench/history/aarch64.jsonl`.

  | Workload | Before | After |
  |---|---|---|
  | `boot_to_agent_ready` (s, median of 3) | 33.00 (64.77, 32.88, 33.00) | 32.76 (32.76, 33.39, 32.68) |
  | `boot_mips` (median of 3) | 543.89 | 548.08 |

  Host load: the load average was 8.6 at the start of the before row and
  5.8 at the end of the after row (32 CPUs). Inside the pin 0.5 to 0.9 busy
  CPUs per repeat (the VM), outside it 2.8 to 5.1 of 28. The first repeat of
  the before row took 64.77 s, the first boot of the session (the cause was
  not looked into; a cold page cache of the template is likely), and the
  other five repeats lie within 0.71 s of each other.
  The rows do not move: the `virt` path did not get slower. The change on
  that path is a branch per poll (`release_secondaries` returns at once
  without a spin table), the `CNTFRQ_EL0` write at a CPU start, and
  optional fields in `Virt`; the emulator core and the JIT are unchanged.
  An earlier try on `ed8c53a7` hung twice in its guest in
  `apparmor_parser` while another card's bench and this card's lockstep
  shared helios. The Pi 4B's own boot to the root panic takes 15 to 24 s
  (debug build).

## Status of the proofs of RC1

| Proof | Status |
|---|---|
| RO1 for each device that QEMU has | Holds: six replays in `just ci::check`, nine allowed differences with reasons. |
| RO2 from the kernel entry to the first access to a device that RC1 lacks | Holds to its end point: 1,564,001,535 instructions from the entry to the first read of a device that this machine lacks (`0xfe00a020`, the ASB of the power manager) with no CPU difference, run 4 above (card #1270). RC1 itself reached 1.27 billion of them. |
| S1, the kernel to "no root device" | Holds (`just raspi-s1`, outside `just ci::check`: its inputs are fetched). |
| RU3, RU5 | Measured for Raspberry Pi OS on QEMU and on our machine; Ubuntu with RC3. |
| Speed before and after (#1205) | The aarch64 boot row does not move: 33.00 s before, 32.76 s after (above). |

## Left for later cards

RC2 (the SD card and EMMC2), RC3 (the firmware stage, RF6, the agent's
UART with a clock), RC4 (the framebuffer tags), RC5 (PCIe and the VL805),
RC6 (GENET), RC7 (snapshots, RG7).
