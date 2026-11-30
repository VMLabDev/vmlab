---
slug: phase-raspi-rc13
kind: verification
created: 2026-11-30
card: 1387
---

# RC13 of phase raspi: the six boards of B1 and acceptance

The verification report of row RC13 of `DESIGN.md`. The codes are those of
the design. Every number is *measured* on helios on 2026-11-30 unless it
says otherwise.

## What the card built

- **The board tables of the 3B+, the 3A+, the CM3, the CM3+ and the Zero
  2 W** (`vmlab-hv-proto` `RaspiBoard`, `raspi.rs`, the firmware stage's
  `Model`). All six boards of B1 are the Pi 3B's machine of RC10 to RC12
  (the map of RD3, the two controllers, the Cortex-A53, 19.2 MHz) with a
  table of their own:

  | Board | RAM | Revision (Sony UK) | Tree the stage loads | Filters | NIC |
  |---|---|---|---|---|---|
  | `pi3b` | 1 GiB | `a02082` | `bcm2710-rpi-3-b.dtb` | `[pi3]` | the LAN9514's own |
  | `pi3bplus` | 1 GiB | `a020d3` | `bcm2710-rpi-3-b-plus.dtb` | `[pi3]`, `[pi3+]` | the LAN7800 behind two LAN7515 hubs |
  | `pi3aplus` | 512 MiB | `9020e0` | `bcm2710-rpi-3-b-plus.dtb` | `[pi3]`, `[pi3+]` | USB adapter (Q4) |
  | `cm3` | 1 GiB | `a020a0` | `bcm2710-rpi-cm3.dtb` | `[pi3]` | USB adapter (Q4) |
  | `cm3plus` | 1 GiB | `a02100` | `bcm2710-rpi-cm3.dtb` | `[pi3]` | USB adapter (Q4) |
  | `zero2w` | 512 MiB | `902120` | `bcm2710-rpi-zero-2-w.dtb` | `[pi0]`, `[pi02]` | USB adapter (Q4) |

  The boot partition of Raspberry Pi OS has no tree of the 3A+ or of the
  CM3+: their firmware loads the 3B+'s and the CM3's. A RAM size the board
  is not made with is refused, naming the sizes (Q6). The NIC model must be
  the board's (`lan7800` on the 3B+, `lan9514` on the others); RC12's
  LAN7800 on a Pi 3B is now the 3B+.
- **The adapter of Q4.** The 3A+, the Zero 2 W and the CM3 and CM3+ on
  their IO board have no wired network and no hub on the board. The machine
  plugs a generic USB 2.0 hub on the DWC2's root port, a USB2514
  (`0424:2514`, four removable ports; the hub chip of the LAN7515), with the
  LAN9514's network function (`0424:ec00`, `smsc95xx`) on port 1 as a USB
  network adapter, the keyboard on port 2 and the tablet on port 3
  (`raspi.rs` `b1_usb`).
- **The firmware stage for B1** (RF, RG6). `Model` has the six boards:
  their filters, board types, trees, `kernel8.img`, and 64 MiB of
  `gpu_mem` by default. A board of B1 boots with `board_firmware` like a
  board of B2. Two edits that B1 needed:
  - the stage adds `8250.nr_uarts=1` to the command line when neither the
    tree's `bootargs` nor `cmdline.txt` has the key. The trees of the
    boards whose mini UART is the console have it; the CM3's has not, and
    there the agent's mini UART did not register (`bcm2835-aux-uart
    3f215040.serial: error -EINVAL: unable to register 8250 port`), RF6;
  - `otg_mode` on a board of B1 is named and not applied: its USB host is
    the DWC2.
- **The RNG and the thermal sensor of B1** (RD3). The RNG of the BCM2835
  family at `0x3f10_4000` (`bcm2835/rng.rs`), which `/dev/hwrng` reads: the
  first boot of Raspberry Pi OS takes its new disk ID from it
  (`scripts/local-bottom/set_partuuid` of its initial RAM disk: `dd
  if=/dev/hwrng`), and without it the boot waited at "Setting new disk
  ID..." for ever. The sensor at `0x3f21_2000` is a register file of tier
  T2 (`Kind::Thermal`) whose status reads valid. Both answer as QEMU's
  `raspi3b` does over qtest (the values are in the unit tests).
- **Remote wakeup through the hubs and the DWC2.** Raspberry Pi OS
  autosuspends the USB keyboard and the hub at its login, and nothing woke
  them: Alt+SysRq+B typed at the login did nothing (with
  `usbcore.autosuspend=-1` it rebooted). A hub now resumes a suspended port
  whose device signals a remote wakeup and sets its suspend change
  (`UsbDevice::resume_ports`, USB 2.0 11.9), which its own `remote_wakeup`
  passes upstream; the DWC2 polls it each millisecond and, on a suspended
  root port, drives resume (`PRTRES`) and raises `WkUpInt` (GINTSTS bit
  31); clearing `PRTRES` ends the resume and takes the port out of suspend.
- **RG7 for B1: snapshots.** Every device of the B1 machines keeps a
  snapshot section: the ARM-local controller (its registers, the levels of
  its inputs, the mailboxes of the IPIs and the local timer), the legacy
  controller (its enables, the FIQ source and its input levels), the MPHI,
  the DWC2 (its registers, channels and frame counter) with the device
  tree behind it (each `Attached` device's address and control stage, the
  hubs' port bits, the LAN9514's register file, EEPROM, PHY and partial
  frame, the LAN7800's register file and PHY, the keyboard and the tablet),
  the RNG and the thermal file, beside the devices that B2 shares (system
  timer, mailbox, DMA engine, power manager, aux block, radio's SDHCI,
  register files) and SDHOST with its card. Both controllers drive their
  outputs again at a restore. Frames received from the switch and not yet
  handed to the guest are not kept. `virt.rs`'s `Controller::snapshot`
  gives both controllers of B1, in the order of a restore. A Raspberry Pi of
  either group takes online and offline snapshots, and a disk may carry
  `vmstate` on every board. Reset in place and the debug port work as on
  B2 (the S1 below).
- **The vmlab side for B1** (RV1). `board = "pi3bplus" | "pi3aplus" |
  "cm3" | "cm3plus" | "zero2w"` now resolve to vmlab-hv's machine of the
  board instead of a refusal naming RC13; `Board::snapshots` is true on
  every modelled board; the CM3+'s NIC is the LAN9514 adapter (Q4), not a
  LAN7800. The PRD (§22.6), the manual (the `board` rows of the VM and
  template references, the board rules, the profiles) and `CLAUDE.md` say
  so.

Shared interfaces that changed: `RaspiBoard` has five more variants;
`raspi::Model` six more; `UsbDevice` has the default method
`resume_ports`; `Mphi` keeps its level; `regfile::Kind::Thermal` and
`bcm2835::rng` are new; `Controller::snapshot` gives a list.

## Sources read

RS3: the trees `bcm2710-rpi-3-b.dtb`, `-3-b-plus.dtb`, `-cm3.dtb` and
`-zero-2-w.dtb` of the pinned Raspberry Pi OS image, as data (`dtc`,
`fdtget`: the models, the aliases, the USB nodes, the expander's line
names, the UART clocks and the `bootargs`), and its `config.txt`; Ubuntu's
`config.txt`. The public documentation of revision codes and of the
`config.txt` filters, *from memory*. The initial RAM disk of the image
(`set_partuuid`, a shell script of Raspberry Pi OS), as data. RS6: QEMU
11.1.3's `raspi3b` over qtest for the RNG and the thermal sensor. RS5
*from memory* for the RNG's layout (FreeBSD `bcm2835_rng.c`, not opened).
USB 2.0 chapter 11 for the hub's resume. No QEMU source was read, no Linux
source, and no file under `target/arm` (X1).

## The proofs of the row

### RG7: snapshots on each board (inside `just ci::check`)

`vmlab-hv-tests/tests/s1_raspi_snapshot.rs` has a test for each of the six
boards of B1 beside the three of B2: a program of ours boots from a qcow2
SD card through the firmware stage, prints the board's revision (from the
mailbox) and its command line, and counts bytes on the PL011; online,
`snapshot_save`, two bytes, `snapshot_load`, and the count goes on from the
save; offline, a disk-only snapshot of the stopped card, another
`cmdline.txt`, a refused `snapshot_load` of it, the snapshot applied, and
the first command line again; then the debug port reads the count from
guest RAM and a CPU's registers while paused. The program reaches the
mailbox and the PL011 at the B1 base on those boards. Result on helios:
9 passed in 32.6 s (commit `8008fa53`).

Unit tests: the DWC2 with its hub, keyboard and LAN9514 enumerated, then
saved and restored into a new machine, where the keyboard at its address
types and the network function keeps what the driver set, and a board
with other devices refuses the section (`usb/dwc2/tests.rs`); the MPHI,
the legacy controller and the ARM-local controller each round-trip and
drive their lines again (`bcm2835/snapshot_tests.rs`); a suspended
keyboard with a key resumes its hub port (`usb/hub.rs`); the RNG and the
thermal sensor against QEMU's answers; the firmware stage for the six
boards (filters, trees, board types, memory, RF6) and the added 8250 port
(`raspi/tests.rs` of the firmware); the board tables, revisions, RAM
sizes and NICs (`raspi/tests.rs` of the VMM); the vmlab descriptions of
the six boards (`describe.rs`).

### RO4: the unmodified image on each board (outside `just ci::check`)

`just raspi-s1-firmware` (hv/) runs `s1_raspi_firmware.rs`, which now has
a test for each board of B1: the pinned Raspberry Pi OS Lite
(`2026-10-06-raspios-trixie-arm64-lite`) boots through the firmware stage
(4 vCPUs, the board's RAM, a qcow2 overlay on the image, release build,
no kernel and no tree from outside) to the serial login, with the
board's model, the Cortex-A53 (`0x410fd034`), all CPUs at EL1, the agent's
mini UART as `ttyS0` and the stage's `vc_mem` split on the command line;
then Alt+SysRq+B on the USB keyboard behind the DWC2's hub restarts the
machine through the power manager, the stage runs again, and the second
boot reaches the login. The 3B+ test also checks the LAN7800 behind its
two hubs, and the four adapter boards the USB2514 hub with four ports and
the `smsc95xx` adapter on it. Results, commit `8812b5f8` (the code of the
last commit):

| Board | To the login (s) | Keys to the kernel again (s) | Keys to the second login (s) |
|---|---|---|---|
| `pi3b` | 50.6 | 4.3 | 48.3 |
| `pi3bplus` | 44.6 | 3.8 | 41.8 |
| `pi3aplus` | 43.1 | 3.8 | 42.3 |
| `cm3` | 48.6 | 3.8 | 53.8 |
| `cm3plus` | 50.6 | 3.8 | 40.3 |
| `zero2w` | 44.1 | 3.8 | 42.8 |

(The `pi3b` row is of the run before the CM3 fix; its log has the same
lines after it, in the group run of `pi3b`, `pi3bplus` and `pi3aplus`:
43.6 s, 3.8 s, 41.8 s.)

Ubuntu Server 26.04.1 for Pi on the Pi 3B, by hand (`b1387/run-pi3b`):
through `os_prefix=current/`, `current/vmlinuz`, `current/initrd.img` and
`current/bcm2710-rpi-3-b.dtb`, the login on the serial console 66 s after
the start, with the agent's `ttyS0`. **Its USB is not up**: Ubuntu's
`config.txt` has `dtoverlay=dwc2` under `[all]`, which the stage merges
(RC18), so the kernel's upstream `dwc2` driver owns the controller in OTG
mode in place of `dwc_otg`, and no USB device was enumerated. So Ubuntu on
a board of B1 has no network and no keyboard yet. It is not a test.

Not run: the boot to agent ready with the first-boot files of RV2 on a
board of B1 (the template build of RC8 with its emulated first boot), and
Raspberry Pi OS with desktop, which no file of the tests pins yet.

### RO3: the log of the guest (without the QEMU side)

The driver lines of the first boot of each board that name a failure,
from the RO4 logs, each with its reason. No device of tier T1 has a probe
error.

| Line | Boards | Reason |
|---|---|---|
| `bcm2708_fb soc:fb: Unable to determine number of FBs. Disabling driver.` and its probe error -2 | all | The S1 runs have no `display`: the mailbox reports no display. With one the framebuffer of RC4 probes. |
| `bcm2835_vchiq 3f00b840.mailbox: failed to set channelbase` | all | `VCHIQ_INIT` answers failure by design (RD1). |
| `... there is not valid maps for state default` (`bcm2835-aux-uart`, `bcm2835_vchiq`) | all | Pin control: the tree has no pin group for that state; the driver goes on. |
| `brcmvirt-gpio soc:firmware:virtgpio: Failed to map physical address`, its probe error -2, and `leds: deferred probe pending: ... '/leds/led-act'` | `pi3b`, `cm3`, `cm3plus` | The virtual GPIO of the activity LED (a framebuffer tag that RD1 does not answer); GPIO functions are out of scope (RQ1). |

The QEMU side of RO3 was not run.

### RO2 for Raspberry Pi OS Lite on `raspi3b` to the login

Not run. RC11's run to the mount of the root took 1,722,613,760
instructions in 3,440 s (0.50 million a second) on one vCPU; the boot to
the login executes on the order of 10^10 instructions on each vCPU of our
machine (the JIT counters of the RO4 runs pass 4.5 x 10^10 per vCPU by the
first minutes after the login, idle loops included), which in lockstep is
days. The devices that RC11's run went past (the RNG, the DWC2, the
thermal sensor) are now all in the machine, so the next run of `just
raspi3b-sd-lockstep` needs no `--past-missing`.

### RO7: the manual boot checklist

The checklist is for a person, and no person ran it. What the automated
runs above show, per item, on all six boards:

| Item | Shown |
|---|---|
| 1. The kernel log from its first line on the serial console | Yes (RO4). |
| 2. The root mounts from the SD card; the first boot resizes it | Yes: the initial RAM disk resizes the partition, sets the disk ID from `/dev/hwrng`, `systemd-growfs-root` runs. |
| 3. A login on the serial console and on the framebuffer | Serial yes; the framebuffer not checked on B1. |
| 4. A DHCP lease and `apt update` | Not run here; RC12's S1 has the lease and 100 MiB each way on the Pi 3B (LAN9514) and through the LAN7800. |
| 5. Keys at the framebuffer console, the pointer on the desktop | Keys yes (SysRq through the hub keyboard after autosuspend); the pointer not checked. |
| 6. `vcgencmd get_throttled`, `/proc/cpuinfo` | Not run (no login session). The revision codes are tested at the mailbox. |
| 7. `reboot` comes back; `poweroff` ends the machine | The reboot path yes (SysRq-B, the watchdog reset, the stage again). `poweroff` not run on B1. |
| 8. A snapshot during a file copy | Snapshots yes on each board (RG7 above), not during a copy. |
| 9. The agent answers, `vmlab exec` runs | Not run on B1 (needs the template build). The agent's `ttyS0` registers on all six. |
| 10. Four cores online | Yes: four CPUs start and "All CPU(s) started at EL1". |

## Measurements

- **Speed (the bench pin of #1205).** Not measured. `bench/run.py
  --backend vmlab-hv --arch aarch64 --vcpus 1 --suite boot --guest
  debian-13 --repeats 3 --cpus 14-15,30-31` with the "before" binary
  (`e338e08c`, `next` at the start, built under `b1387/next`) refused to
  start: `need 1 VM slots; running project VM PIDs` (other cards' VMs on
  helios). The `virt` path does not run the changed code: the emulator,
  the GIC and the xHCI are unchanged; `UsbDevice::resume_ports` is a no-op
  default that only the DWC2 calls; `Controller::snapshot` runs only in a
  snapshot.
- **The boots of RO4** (above): 43 to 51 s to the login, 40 to 54 s from
  the keys to the second login.

## Differences from the board

- The 3A+, the Zero 2 W and the CM3 and CM3+ have a USB2514 hub and a
  LAN9514 network function plugged in (Q4). The 3A+ runs the 3B+'s tree
  and the CM3+ the CM3's, as their firmware does, so the 3A+ reports the
  model "Raspberry Pi 3 Model B+".
- Every board of B1 reports the clocks of the 3B (1.2 GHz ARM) and the
  expander directions of the 3B; the 3B+ and 3A+ run at 1.4 GHz and the
  Zero 2 W at 1 GHz on the board.
- The MAC of each board's network function has the OUI of the Raspberry Pi
  Foundation (`b8:27:eb`).

## Status of the proofs of RC13

| Proof | Status |
|---|---|
| The board tables of the five boards, the adapter of Q4 | Built, with unit tests in `just ci::check`. |
| RG7 for B1 | Holds: S1 snapshot tests on the six boards (online, offline, the debug port) in `just ci::check`. |
| The vmlab side for B1 | Built: the six boards resolve and describe, with snapshots, in `just ci::check`. |
| RO4 per board | Holds to the serial login and through a reboot from inside on all six, with Raspberry Pi OS Lite (outside `just ci::check`: the image is fetched). Not shown: agent ready, the desktop image, Ubuntu with USB. |
| RO3 per board | Partly: the failure lines with their reasons, without the QEMU side. |
| RO2 to the login | Not run (days of lockstep at RC11's rate). |
| RO7 per board | Not run by a person; the items that the automated runs show are listed. |
| Speed before and after (#1205) | Not measured: the bench's VM slot gate refused on a shared host. |

## Left for later cards

Ubuntu on group B1: the upstream `dwc2` driver that its `dtoverlay=dwc2`
selects, in OTG mode, on our DWC2. The virtual GPIO tag of the activity
LED. The agent-ready boot of a B1 template and the RO7 checklist by a
person. RO2 to the login. The bench pair.
