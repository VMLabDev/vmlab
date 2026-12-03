---
slug: phase-asahi-z13
kind: verification
created: 2026-12-01
card: 1467
---

# Z13 of phase asahi: I2C, the port controller and the PHY

The verification report of row Z13 of `DESIGN.md`. The codes are those of
the design. Every number is *measured* on helios on 2026-12-01 at the
commits of the branch `card-1467`, unless it says otherwise.

## What the card built

Each part has its mark (S1): E with the guest that exercises it, or D for
a part known from documentation only.

- **N16, the I2C controllers** (`vmlab-hv-devices/src/apple/i2c.rs`): the
  five `apple,i2c` blocks of `t8103.dtsi` at `0x2_3501_0000` and on, on AIC
  IRQs 627 to 631. The PA Semi SMBus protocol of both drivers: a write of
  the transmit FIFO runs at once (a start with the address and direction,
  a read of a count into the receive FIFO, a data byte, a stop on any
  entry), `XEN` at the end of a transfer, `MTN` for an address that no
  target acknowledges, `MTE` always and `MRNE` while the receive FIFO has a
  byte, write-1-to-clear, the interrupt as a status bit under the mask,
  and the control's FIFO resets. E: m1n1 (`src/i2c.c`) and Linux's
  `i2c-apple` (`i2c-pasemi-core.c`), which waits on the interrupt. D: the
  revision reads 0 (no open text gives it, and m1n1 never sets the enable
  bit that Linux sets from revision 6), the depth of the receive FIFO, and
  every error that a bus with clock stretching or arbitration can have.
- **N16, the port controllers** (`vmlab-hv-devices/src/apple/cd321x.rs`):
  `usb-pd@38` and `usb-pd@3f` on the first bus, one for each type C port.
  The block protocol (the length of a register first), `VID`, `MODE` (`APP
  `), `CMD1` and `DATA1` with `SSPS` and `!CMD` for any other command, the
  system power state (3 at power-on, 0 after `SSPS`), the nine bytes of the
  event, mask and clear registers of the CD3218B12, and a device attached
  to each port: the plug, connected without Ra, the port as the power
  source and the data host, type C current with no power delivery, a USB 2
  data connection, and a dual-role port with data role swap. E: m1n1
  (`tps6598x_powerup`, `tps6598x_disable_irqs`) and Linux's `tps6598x`
  driver (its probe of a `cd321x`). D: the value 3 of the power state at
  power-on, the events at power-on (the plug event and the three status
  updates), and the interrupt ([`Cd321x::interrupt`], an event under its
  mask), which the machine wires to nothing: the pin controller has no
  interrupt model, and Linux finds the device at its probe (F3).
- **N17, the type C PHY** as register files: of each port, the USB2 block
  and the pipe handler, at the addresses that mainline's `t8103.dtsi` gives
  the nodes `phy@383000000` and `phy@503000000` (W4 at `7cd8495c`). E:
  m1n1's `usb_phy_bringup` writes both. The PHY's other three blocks and
  every behaviour beyond storing are not built: no guest of this card
  touches them (D7, F2).
- **The ADT nodes m1n1 drives them by**: `/arm-io/i2c0` (`i2c,s5l8940x`)
  with the manager `hpmBusManager` (`usbc,manager`) and `hpm0` and `hpm1`
  (`usbc,cd3217`, `hpm-iic-addr`); `atc-phy<n>` (the USB2 block as its
  first `reg`), `usb-drd<n>` (the pipe handler as its fourth) and
  `dart-usb<n>` without a `mapper-usb` child, so m1n1 starts no USB gadget;
  and the power manager tables `ps-regs` and `devices` in the form of
  m1n1's `struct pmgr_device`, nine states of `t8103-pmgr.dtsi` (`sio_busif`,
  `sio`, `i2c0`, and `atc<n>_usb_aon`, `atc<n>_common`, `atc<n>_usb` of each
  port) with numbers of vmlab-hv's own (V3 source 4) and the parents of the
  Linux tree. Each node has its power state in `clock-gates` (F1).
- **Snapshots and reset.** Each controller and each port controller is a
  section of its own (`apple/i2c<n>`, `apple/hpm<n>`), and the PHY's blocks
  are register files; a reset of the machine puts them back to power-on.
- **P7 for the row.** `tests/asahi/linux-z13.config` (`I2C`, `I2C_APPLE`,
  `USB_SUPPORT`, `TYPEC`, `TYPEC_TPS6598X`) over the configurations of Z5,
  the stage `z13` of `scripts/asahi-linux.sh` with the initramfs of G1,
  `asahi-g1.sh` builds it for `ci::hv-gate`, which hands it to the seam as
  `VMLAB_HV_TEST_APPLE_Z13_LINUX`. `just asahi-z13` in `hv/` builds the
  inputs and runs the seam.

## The proofs of the row

### P3

Unit tests in `just ci::check`:

- `apple/i2c/tests.rs`: a write and a read with a repeated start reach the
  target and end with `XEN`; an absent address gets `MTN` and its bytes go
  nowhere; the interrupt is a status bit under the mask, as Linux waits; the
  control empties the FIFOs, drops the transfer and keeps the rest; a
  snapshot keeps the FIFO and the status, and a reset clears them.
- `apple/cd321x/tests.rs`, each through the I2C controller as the driver
  fills its FIFO: Linux's probe of a `cd321x` (`VID`, the power state,
  `SSPS`, `MODE`, the mask, the status, the system configuration, the power
  and data status, the events and their clear); an unknown command and an
  invalid power state read back as `!CMD`; m1n1's power-up and its save,
  clear and restore of the nine bytes of the mask; a register that the model
  lacks has length 0; a snapshot and a reset.
- `vmlab-hv-vmm/src/apple/tests.rs`: the ADT of card Z13 (the I2C bus, the
  port controllers, the PHY's blocks, and each `clock-gates` resolving
  through `devices` to the state of the Linux tree); both port controllers
  answer on the machine's bus, the end of a transfer is pending at the AIC
  on 627, `SSPS` reaches the second, and the port controllers and the
  PHY's blocks come back from the snapshot sections after a reset.

### The seam: Linux reports a device on each type C port

`linux_reports_a_device_on_each_type_c_port` in `s1_apple.rs`, run on
helios with `cargo test --release -p vmlab-hv-tests --test s1_apple
linux_reports_a_device` against the inputs of `asahi-m1n1.sh` and
`asahi-linux.sh ... z13` (commit `c1647dcf`): the 16K Linux 6.18.36 at
EL2 on `apple-m1`, 2 vCPUs. Exit 0, 1 passed.

- m1n1 reads the power manager tables and powers the first I2C bus and
  both ports up; its log has no line of `i2c:`, `tps6598x`, `usb:` or a
  power manager timeout:

  ```
  pmgr: Cleaning up device states...
  pmgr: initialized, 9 devices on 1 dies found.
  ```

- Linux binds both port controllers and registers a port and a partner for
  each; the kernel log has no line of `tps6598x`, `i2c` or `typec`:

  ```
  == /sys/class/typec ==
  port0
  port0-partner
  port1
  port1-partner
  == roles ==
  port0 [host] device [source] sink no
  port1 [host] device [source] sink no
  == i2c clients and the kernel log ==
  0-0038 tps6598x
  0-003f tps6598x
  ```

  Each line of the roles is the data role, the power role and whether the
  partner supports power delivery.
- The log of vmlab-hv has no undefined register or instruction and no
  command that the port controller does not know.

### The seams of the stages before, with the power manager tables

The tables of F1 change m1n1's way through every boot, so the seams of Z1
to Z5 ran again on helios on this branch:

- Z5 (`linux_with_16k_pages`, the snapshot under load at 8 vCPUs, the
  watchdog reset at EL2, the boot stage), with the z13 kernel as the 16K
  kernel: 3 passed.
- Z2 and Z3 (`linux_reaches_the_initramfs_shell_at_1_2_and_8_vcpus`,
  `m1n1_names_both_core_types`), with the 4K kernel of G1 at EL1: 2 passed.
- Z1 and Z5's U-Boot (`m1n1_prints_its_banner`, `m1n1_starts_u_boot`),
  U-Boot 2025.10 built by `asahi-uboot.sh`: 2 passed.

The seam of Z6 (perf) and of Z7 (virtio) did not run: their kernels are
those of Z5 and G1 with other drivers, and the part of m1n1 that this card
changes is the same in every boot above.

## Findings

- **F1. m1n1's power manager is initialised now.** Z2's F3 left it
  uninitialised, as no open text gives the content of the `ps-regs` and
  `devices` tables of the T8103. m1n1 cannot reach the I2C bus or bring a
  PHY up without them: `i2c_init` and `usb_phy_bringup` power their node up
  by its `clock-gates` first and stop when that fails. The card builds the
  tables in m1n1's form with the nine states it needs, at the offsets of
  `t8103-pmgr.dtsi` and with numbers of our own. Every other node that
  m1n1 powers by name has no `clock-gates` and fails as before
  (`pmgr: Error getting node /arm-io/sgx`), now with that message rather
  than "called before successful pmgr_init()".
- **F2. Only m1n1 exercises the PHY.** Linux 6.18.36, the kernel that P7
  pins, has no driver of the type C PHY and no `phy@383000000` or `usb@`
  node in `t8103.dtsi`; mainline at `7cd8495c` has both (`drivers/phy/
  apple/atc.c`, 2,339 lines in T2's count, and the DWC3 nodes). Its blocks
  and its tunables belong with Z14, which brings the DWC3 host. The PHY of
  this card is the two blocks m1n1 writes.
- **F3. The port controllers' interrupt is wired to nothing.** The Linux
  tree puts it on pin 106 of `pinctrl_ap`, level low, and the pin
  controller is a register file of Z2 with no interrupt model. Linux's
  driver requests the interrupt, finds the device at its probe from the
  plug in the status, and never needs the interrupt for a device that is in
  the port from power-on. A device that comes or goes at run time (Z14's
  network function, if it is hot-plugged) needs the pin controller's
  interrupts first.
- **F4. m1n1 disables the Linux nodes of the other I2C controllers.**
  `FDT: Disabling missing device /soc/i2c@235014000` (and `...18000`,
  `...1c000`): m1n1 disables a node of the Linux tree whose address no ADT
  node has. The machine decodes all five controllers, and the ADT names
  only `i2c0`, the bus m1n1 drives. No device of this card is on the others
  (the J274 puts its audio codec on `i2c2`, out of the design).
- **F5. No orientation in sysfs.** The Linux tree of 6.18.36 gives the
  port controllers no `connector` node, so the type C class has no
  orientation switch and no `orientation` attribute; the seam reads the
  roles and the partner's power delivery instead.

## Speed (the bench pin of #1205)

The pin of #1205, `taskset -c 14-15,30-31`, around the boot of the z13
kernel on `apple-m1`: release builds of `next` at `6d0814a6` (the base of
this card) and of this card at `c1647dcf`, alternating, helios at a load
average of 9.4 to 12.5 (other cards' jobs ran). The time is from the
start of the process to `asahi init: shell` in the serial log, polled
every 20 ms (`b1467/boot.py` on helios).

| Build | 1 vCPU (s) | median | 8 vCPUs (s) | median |
|---|---|---|---|---|
| base | 2.07, 2.01, 2.01, 1.99, 1.99 | 2.01 | 6.30, 6.13, 6.26, 6.95, 6.57 | 6.30 |
| branch | 2.09, 2.03, 2.03, 2.01, 2.08 | 2.03 | 6.21, 6.82, 6.41, 5.97, 6.70 | 6.41 |

The row of 1 vCPU moves by 0.02 s, the time of the transfers that m1n1
and Linux now make to two port controllers that answer. The row of 8
vCPUs spreads over 0.8 s in each build (the WFE spin of m1n1's
secondaries, Z2 F4) and the ranges overlap. The card adds no work to a
path of compiled code: the devices are on the MMIO bus. The aarch64 boot
row of the bench (`bench/run.py --arch aarch64 --suite boot --guest
debian-13`) did not run, as in Z3, Z5 and Z6: its inputs are not on
helios.

## Shared interfaces changed

None. The card adds `vmlab-hv-devices::apple::{i2c, cd321x}` (the
`I2cTarget` trait is new and local to the I2C controller) and uses the
`Node::bytes` of the ADT builder for the first time in the machine.

## Open

- The pin controller's interrupts, for a port controller's interrupt (F3).
  Done by card #1555, `Z13-F3-REPORT.md`.
- The PHY's core, `lpdptx` and `axi2af` blocks, its tunables and the
  driver of mainline: with Z14 (F2).
- A command of the port controller other than `SSPS`, the power delivery
  registers and alternate modes: D, no guest of this card uses them.

## Sources read

- W4: Linux 6.18.36's `drivers/i2c/busses/i2c-pasemi-core.c`,
  `i2c-pasemi-platform.c`, `i2c-pasemi-core.h`, `drivers/usb/typec/tipd/
  core.c`, `tps6598x.h`, the Kconfig of `drivers/i2c/busses`,
  `drivers/usb/typec` and `drivers/usb/typec/tipd`, and
  `arch/arm64/boot/dts/apple/t8103.dtsi`, `t8103-jxxx.dtsi`,
  `t8103-j274.dts`, `t8103-pmgr.dtsi`; mainline at `7cd8495c`:
  `t8103.dtsi` and `t8103-pmgr.dtsi` (the nodes of the type C PHY, the
  DWC3 and their power states), with `drivers/phy/apple/atc.c` fetched to
  see that it exists. Read for facts, nothing copied.
- W2: m1n1 v1.9.9 (MIT): `src/usb.c`, `src/i2c.c`, `src/tps6598x.c`,
  `src/pmgr.c`, `src/main.c`. Read for facts, nothing copied.
- No Apple file, no Apple device tree, no macOS boot chain (D1, D2, O32).
