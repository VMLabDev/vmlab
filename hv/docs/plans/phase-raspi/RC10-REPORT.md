---
slug: phase-raspi-rc10
kind: verification
created: 2026-11-29
card: 1290
---

# RC10 of phase raspi: the Pi 3B machine with its two interrupt controllers

The verification report of row RC10 of `DESIGN.md`. The codes are those of
the design. Every number is *measured* on helios (QEMU 11.1.3) on
2026-11-29, with the inputs pinned below, unless it says otherwise.

## What the card built

- **RG2, the two controllers of group B1.** `vmlab-hv-devices/src/bcm2836/`:
  `local.rs`, the ARM-local controller (`brcm,bcm2836-l1-intc`) at
  `0x4000_0000`, which drives the IRQ and the FIQ of each core from the
  four timer lines of each core, four mailboxes per core (the IPIs), the
  IRQ and FIQ of the legacy controller by the GPU route, and the local
  timer; and `armctrl.rs`, the legacy controller
  (`brcm,bcm2836-armctrl-ic`) at `0x3f00_b200`, with the 64 GPU and eight
  ARM interrupts, the shortcuts of the basic pending register and the FIQ
  select. A source enabled for both the IRQ and the FIQ goes to the FIQ.
  `virt.rs` gains a third `Controller`, `Bcm2836`, which a snapshot does
  not hold yet (a raspi machine takes no snapshot, RG7).
- **The `cortex-a53` model (RK1, RK2).** `CORTEX_A53` in `sysreg.rs`: the
  3d CPU with QEMU's `MIDR_EL1` `0x410f_d034` and `REVIDR_EL1` `0x100`.
  The 3d CPU is QEMU's `cortex-a53` already but for its allow-list, so no
  new probe was needed: the probe file of card C6
  (`tests/qemu-cortex-a53-sysregs.txt`) is the measurement. The test
  `the_cortex_a53_is_qemus_outside_what_the_emulator_leaves_out` holds the
  remaining differences to that allow-list (EL2, EL3, AArch32, the PMU,
  the 64K granule, big-endian). The cache geometry and the 40 bits of
  physical address are the A53's.
- **The Pi 3B (RG1 for B1, the map of RD3).** `RaspiBoard::Pi3b` in
  `vmlab-hv-proto` (`{"raspi": "pi3b"}`), and in `raspi.rs` the map `b1`
  and its wiring from the tree `bcm2710-rpi-3-b.dtb`: the system timer
  (GPU 0 to 3), the DMA engine (GPU 16 to 26), the mailbox with the
  framebuffer (ARM 1), the power manager, the PL011 (GPU 57, com1), the
  aux block and mini UART (GPU 29, com2), the clock manager and GPIO files,
  and the radio's SDHCI with no card (GPU 62), all at the B1 base
  `0x3f00_0000`; the generic timer on lines 1 (non-secure physical) and 3
  (virtual) of the local controller. 1 GiB of RAM (Q6), 1 to 4 vCPUs, the
  counter at 19.2 MHz (RK5), the spin table at `0xd8 + 8 n` as on the 4B
  (RK6), and the kernel and tree loaded where QEMU's `raspi3b` loads them
  (`0x20_0000` and `0x0800_0000`, the same as `raspi4b`: the two runs of
  RO2 meet at that entry). The mailbox answers revision `0xa02082` (a Pi
  3B 1.2 by Sony UK), the DMA mask `0x7f35` of the tree, the eight pins of
  the Pi 3B's expander, and the clocks of a Pi 3B (*from memory*). Every
  other address from `0x3f00_0000` to `0x4004_0000` is tier T3: SDHOST and
  its DMA (RC11), the DWC2 (RC12), the RNG and the thermal sensor. A Pi 3B
  takes no disk until RC11 brings SDHOST.
- **The lockstep for B1.** `a64_boot_lockstep` takes `--raspi-board pi3b`
  and `--counter-hz`; `boot.rs` runs QEMU's `raspi3b` with its
  `cortex-a53` at EL1 and no PMU. `just raspi3b-lockstep` and `just
  raspi3b-oracle` in `hv/`; `scripts/raspi-s1-inputs.sh` also fetches
  `bcm2710-rpi-3-b.dtb` and dumps the tree of `raspi3b`.

Two shared interfaces changed: `RaspiBoard` has a second variant, and
`virt::Controller` a third (`snapshot` now returns an `Option`).
`raspi::cpu_model` takes the board. A Pi 3B advertises no input capability
and gets no display sockets, as it has no USB host yet.

## Sources read

RS1 *from memory* (the QA7 document "BCM2836 ARM-local peripherals" and
chapter 7 of "BCM2835 ARM Peripherals"), RS3 (the tree
`bcm2710-rpi-3-b.dtb` of `raspberrypi/firmware` at `46c2fa49`, sha256
`f8c5188a…1b38a01`, as data, read with `measure/dtnodes.py`), RS6 (QEMU's
`raspi3b`: its QOM tree and `info qtree`, its two controllers over qtest,
its guest log in the lockstep). No QEMU source was read for this card, and
no file under `target/arm` (X1).

## The proofs of the row

### RO1 for both controllers

`just raspi3b-oracle` (`scripts/raspi3b-intc-oracle.py`) drives QEMU's
`raspi3b` with `accel=qtest`: register accesses, the controllers' inputs
with `set_irq_in` (`gpu-irq`, `arm-irq`, `gpu-fiq`, `cntpsirq`,
`cntpnsirq`, `cnthpirq`, `cntvirq`), clock steps, and the outputs
intercepted with `irq_intercept_out`: the legacy controller's IRQ and FIQ
(which QEMU's `bcm2835-peripherals` passes out as its own `sysbus-irq`),
and the four `irq` or the four `fiq` outputs of `bcm2836-control`. Three
runs into `docs/hwref/raspi3b-intc-oracle.json`: `armctrl` 269 steps,
`local-irq` 627, `local-fiq` 627. `bcm2836/oracle.rs` replays every step on
our models inside `just ci::check` and compares every read and, after every
step, the level of every intercepted output. All three pass with **no
allowed difference**.

What the recording settled, each now a property of our models:

1. A pending register reads the inputs that are high **and** enabled; bit
   8 and bit 9 of the basic pending register are set while pending 1 or 2
   is not 0, shortcuts included.
2. A disable register reads the inverse of its enable register.
3. The legacy controller's FIQ follows its selected source whether or not
   that source is enabled for the IRQ; a FIQ select past 71 is ignored as
   a whole write.
4. QEMU's local controller keeps no control register, prescaler, PMU route
   or core timer: they read 0. Linux's `irq-bcm2836` writes the first two
   once and reads neither, and reads the counter through `CNTPCT_EL0`.
5. The local timer counts down at 38.4 MHz (a reload of 38,400 fires
   between 999 and 1,001 microseconds), repeats, and a write of its control
   register restarts the count and clears its flag.
6. An access that is not a whole word reads 0 and writes nothing.

Unit tests of each controller cover the same behaviour without the file
(eight tests), and a machine test,
`the_two_controllers_carry_a_timer_a_peripheral_and_an_ipi_to_the_cpu`,
runs a small kernel of ours on the Pi 3B that takes three real IRQ
exceptions through a vector table: the virtual timer (local source bit 3),
compare 1 of the system timer through the legacy controller (local bit 8,
basic pending bit 8, pending 1 bit 1), and an IPI through mailbox 0 (local
bit 4).

### RO2 on `raspi3b` from the kernel entry

`just raspi3b-lockstep` runs `a64_boot_lockstep` with `--raspi-board
pi3b`: QEMU's `raspi3b` held at EL1 with no PMU (`-global
cortex-a53-arm-cpu.has_el2=off -global cortex-a53-arm-cpu.pmu=off`) is the
leader, with the pinned `kernel8.img` and `bcm2710-rpi-3-b.dtb` with one
CPU node, and our Pi 3B with one vCPU, QEMU's dumped tree,
`QEMU_CORTEX_A53` and QEMU's 62.5 MHz counter follows, taking the leader's
device reads and the RAM its mailbox wrote, as RC1's run does.

The two runs meet at the kernel's first instruction, `0x200000`: the
leader's stub runs 6 instructions to it, and of the compared registers only
X4 differs there (`0x0` against `0x200000`, the stub's branch register),
which our CPU takes. From there the run is in step, with no CPU
difference, for at least 1,275,068,416 instructions (0.56 million a second), through the kernel's
setup of both controllers (`init_IRQ`), the arch timer at 62.5 MHz, the
mailbox (`bcm2835-mbox 3f00b880.mailbox: mailbox enabled`), the firmware
attach, `bcm2835-dma 3f007000.dma-controller`, to `clocksource: Switched
to clocksource arch_sys_counter`. Both serial logs are identical, 7,773
bytes. After that line the leader's guest writes no further line, at the
same point where RC1's `raspi4b` leader went silent under the plugin and
`-icount`, and the run did not reach the first read of a device that our
Pi 3B lacks. The run was stopped there to end the card. So RO2 holds from the kernel entry for those instructions, and
not to its end point, for the reason that RC1 left open and handed to a
follow-up card (the silent leader is QEMU's under the lockstep harness, and
does not depend on the board).

### S1: the kernel of Raspberry Pi OS on the Pi 3B

Beside the row's proofs, `just raspi-s1` now also runs
`the_raspberry_pi_os_kernel_logs_to_its_root_on_the_pi_3b`: `vmlab-hv`
boots the same kernel 6.18 with the tree that QEMU's `raspi3b` hands it, on
four vCPUs and 1 GiB, and the test reads the serial log and stops the
machine with `quit` on the control socket. Every interrupt of that boot
goes through the two controllers: the timers of four cores, the IPIs, the
mailbox. Result: 1 passed, the root panic in 14.1 s (debug build; the Pi
4B's S1 on the same build: 13.6 s), CPU 0 173 million instructions
(`VMLAB_HV_BOOT_INSTRUCTIONS`; the Pi 4B: 170 million). The log has
`Booting Linux on physical CPU 0x0000000000 [0x410fd034]`, `Machine model:
Raspberry Pi 3 Model B`, `arch_timer: cp15 timer running at 19.20MHz
(virt)`, `smp: Brought up 1 node, 4 CPUs`, `CPU: All CPU(s) started at
EL1`, `raspberrypi-firmware soc:firmware: Attached to firmware`, and ends at
`VFS: Unable to mount root fs on unknown-block(0,0)`. The probe errors in
that log are the devices that are not here yet or are T3 by design:
`dwc_otg` (-22, RC12), the radio's SDIO card on `mmcnr`, the mini UART's
8250 port (-EINVAL, no clock in this tree, as on the 4B until RC3), the
thermal zone (-5), `bcm2835_vchiq` (`VCHIQ_INIT` fails as designed), the
PMU (RK2), and `brcmvirt-gpio` and `bcm2708_fb` (no display in this
machine).

## Status of the proofs of RC10

| Proof | Status |
|---|---|
| RO1 for both controllers | Holds: three replays in `just ci::check`, no allowed difference. |
| RO2 on `raspi3b` from the kernel entry to the first missing device | Holds from the entry for 1,275,068,416 instructions with no CPU difference; the end point was not reached because the leader goes silent after the clocksource switch, as in RC1. |
| The `cortex-a53` model | Holds against the probe of QEMU's `cortex-a53`. |
| S1 (beside the row) | The kernel reaches its root panic on the Pi 3B with four vCPUs (`just raspi-s1`, outside `just ci::check`: its inputs are fetched). |

## The merge bar

`just ci::check` on helios (`stc check card-1290`) at `7ba4d6aa` exited 0:
5,484 passed, 0 failed, 263 ignored over the libtest reports (`main` 2,952,
`hv` 2,097, `wscript` 123, the guest and agent steps 305, `tap` 7). This
report was added after that run; the check of the last commit is in the
card's result.

## Left for later cards

RC11 (SDHOST and the DMA of its blocks), RC12 (DWC2, the hub, the network
functions, input), RC13 (the other boards of B1, RG7 for B1 and the vmlab
side), the RNG and the thermal sensor of B1, and the follow-up of RC1 on
the silent leader, which both `just raspi-lockstep` and `just
raspi3b-lockstep` need to reach the first missing device.
