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

- **The mini UART's transmit FIFO** (round 2). The agent's `dmesg` of a
  Zero 2 W arrived with bytes missing: the mini UART wrote each byte to its
  nonblocking host socket and dropped it when the socket was full. The
  change is RC9's (#1386, its commit `98b390eb`, `aux.rs` taken as it is):
  an 8-byte transmit FIFO that drains as the socket takes bytes, with
  `LSR` and `STAT` reporting it. The poll drains it on every board with an
  aux block.
- **The merge with RC14** (round 2): `next` brought the Pi 5 into the same
  tables (`RaspiBoard`, the stage's `Model`, `Peripherals`). Group B1 and
  the Pi 5 now sit side by side: the B1 RNG, thermal file, revision codes
  and snapshot nodes are B1's only, the 8250 port of RF6 is added only
  where the agent's UART is the mini UART, and the Pi 5 still refuses a
  snapshot (RC17).

Shared interfaces that changed: `RaspiBoard` has five more variants;
`raspi::Model` six more; `raspi::nic_model` gives an `Option` (the Pi 5
has no NIC yet); `UsbDevice` has the default method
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
USB 2.0 chapter 11 for the hub's resume. Round 2: QEMU 11.1.3's `raspi3b`
and `raspi3ap` as running programs, for their kernel logs (RO3) and as the
leader of RO2. No QEMU source was read, no Linux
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

Ubuntu, Raspberry Pi OS with desktop and USB under the upstream `dwc2`
driver moved to card RC13b (#1394) by the leader's decision of round 2.

### RO4 and RO7: Raspberry Pi OS Lite to agent ready on each board (in `just ci::hv-gate`)

Round 2. `vmlab-hv-tests/tests/s1_raspi_b1_acceptance.rs` boots the pinned
Raspberry Pi OS Lite unmodified on each of the six boards (4 vCPUs, the
board's RAM, a qcow2 overlay 1 GiB larger than the image, a release
`vmlab-hv`) through the firmware stage, with RV2's first-boot files written
into the boot partition as `src/template/sdcard.rs` writes them, the
board's network function on the test's DHCP peer, the agent on the mini
UART (`com2`) and the framebuffer as the display. It runs to the serial
login, to agent ready, and through the machine half of RO7. `just
ci::hv-gate` runs it: the gate's image fetch, agent build and variables are
RC9's lines (#1386) taken as they are, so the two cards merge without a
conflict there; `just raspi-b1-ro4` in `hv/` runs it alone. Without the
image or the agent each test skips with a printed reason.

Run on helios at commit `39947a1c` (`just raspi-b1-ro4`, two tests at a
time): **8 passed, 0 failed, in 583.7 s**.

| Board | Serial login (s) | Agent ready (s) | NIC driver, lease | Save / load during the copy (s) | Reboot back to the agent (s) | Power-off, exit 0 (s) |
|---|---|---|---|---|---|---|
| `pi3b` | 80.6 | 84.0 | `smsc95xx`, 10.42.0.50 | 17.1 / 15.6 | 184.6 | 189.4 |
| `pi3bplus` | 78.1 | 85.7 | `lan78xx`, 10.42.0.50 | 13.9 / 26.2 | 195.4 | 198.4 |
| `pi3aplus` | 80.6 | 84.0 | `smsc95xx` (Q4), 10.42.0.50 | 17.7 / 13.0 | 198.4 | 201.6 |
| `cm3` | 75.6 | 82.4 | `smsc95xx` (Q4), 10.42.0.50 | 5.7 / 14.2 | 171.9 | 175.3 |
| `cm3plus` | 72.6 | 79.3 | `smsc95xx` (Q4), 10.42.0.50 | 7.1 / 15.6 | 171.9 | 174.9 |
| `zero2w` | 90.6 | 94.0 | `smsc95xx` (Q4), 10.42.0.50 | 12.8 / 3.8 | 187.9 | 190.8 |

The times are from the start of `vmlab-hv`, on a shared host.

What the test checks on every board, by item of RO7:

1. `dmesg` starts with `Booting Linux on physical CPU` and the board's
   `Machine model`, and so does the serial log.
2. The root is `/dev/mmcblk0p2` and the first boot grew it from
   2,533,359,616 to 3,749,707,776 bytes.
3. The serial login; Enter typed on the USB keyboard brings the getty's
   prompt back on the framebuffer, read with `tesseract` (on the Pi 3B:
   "Debian GNU-Linux 13 raspberrypi tty1 ... My IP address is 10.42.0.50").
4. `eth0` is bound by the board's driver (`smsc95xx` for the LAN9514's
   function, the Pi 3B's own and the adapter of Q4; `lan78xx` for the 3B+'s
   LAN7800) and gets the peer's lease.
5. A name typed on the USB keyboard behind the DWC2's hub reaches the
   getty of tty1, which asks for its password (read off the framebuffer).
6. `/proc/cpuinfo` names the board's model and its revision (`a02082`,
   `a020d3`, `9020e0`, `a020a0`, `a02100`, `902120`). `vcgencmd
   get_throttled` exits 0 but prints its own command back: the mailbox tag
   0x30080 is not answered on this branch. RC9 (#1386) answers it in the
   shared `property.rs`, and the test then requires `throttled=0x0`.
7. A reboot through the agent runs the firmware stage again and comes back
   to the login and to the agent; a power-off through the agent ends
   `vmlab-hv` with exit 0.
8. A 256 MiB copy runs while an online snapshot is saved; the copy ends
   with the right SHA-256, the snapshot is loaded, and the copy ends again
   with the right sum.
9. The agent answers and runs every command above.
10. `nproc` is 4.

`apt update` (item 4) still needs a lab with a way out. The desktop-image
case on the Pi 3B also automates the framebuffer and pointer checks
(items 3 and 5, card #1572).

Two runs before this one failed, and neither failure is in the models:

- **Run 1** (commit `4577f3a9`, three at a time): the Zero 2 W's `dmesg`
  arrived through the agent with bytes missing, and the 3B+'s test hung in
  that read. Cause: the mini UART dropped what its host socket could not
  take. Fixed by RC9's transmit FIFO (above).
- **Run 2** (commit `39947a1c`, three at a time): at 13:58 the shared disk
  of helios was full. The guests' SD writes failed with `ENOSPC`
  (`sd: write at 0x62240000: io: No space left on device`), and the guests
  then logged `sdhost-bcm2835 3f202000.mmc: timeout waiting for hardware
  interrupt` and, on the 3A+, an oops in `bcm2835_finish_data`. RO2's run 1
  ended in the same minute. The rerun with two tests at a time is the run
  of the table.

### RO3: the log of the guest, with the QEMU side

Our side, in the test on all six boards: the `dmesg` read through the
agent has the line of each tier-T1 device that binds (the firmware, the
watchdog, the RNG, both UARTs, SDHOST with DMA, the DWC2, the framebuffer),
`eth0` is bound by its driver, and no T1 device's line names an error.

The QEMU side: `just raspi-ro3` in `hv/` (`scripts/raspi-ro3.py`) boots the
same image on QEMU 11.1.3's `raspi3b` and `raspi3ap`, with the image's
kernel and the board's tree from its boot partition (`bcm2710-rpi-3-b.dtb`,
and for the 3A+ the 3B+'s, as its firmware loads), the root of
`cmdline.txt` and `ignore_loglevel`, and compares the driver lines
(`<driver> <device>: <text>`, time stamps gone, numbers and hex words
normalised) with the `dmesg` that the RO4 test wrote for that board. QEMU
has no 3B+, CM3, CM3+ or Zero 2 W: those boards have our side only.

Neither QEMU machine reaches the login with this image. `raspi3b` resets
itself about 8 s into the first boot, in systemd's start, and boots again
in a loop (204 boots in 25 minutes). `raspi3ap` stops at a synchronous
external abort when `bcm2835-power` reads the ASB at 0x3f00a000, which it
does not map. So the compare covers the kernel's own boot, up to `Freeing
unused kernel memory`, the line before our initial RAM disk and QEMU's
init. Result: **exit 0**.

| Board | Driver lines (ours / QEMU) | The same | Only ours, allowed | Only QEMU, allowed | Not allowed |
|---|---|---|---|---|---|
| `pi3b` on `raspi3b` | 43 / 55 | 35 | 8 | 20 | 0 |
| `pi3aplus` on `raspi3ap` | 38 / 48 | 29 | 9 | 19 | 0 |

The allow-list (`ALLOWED` in the script), each line with its reason:

| Line | Side | Reason |
|---|---|---|
| `usb 1-1 ...`, `hub 1-1 ...`, `smsc95xx`, `lan78xx`, `usbhid`, `hid-generic` | ours | The board's hub, network function, keyboard and tablet on our DWC2 (RD3, Q4); QEMU's DWC2 has no device. |
| `raspberrypi-firmware ... Attached to firmware from ...` | both | Each mailbox answers its own firmware date and variant (RD1). |
| `bcm2708_fb ... Registered framebuffer ... size` | both | Each mailbox allocates its own size (RD7): 1024x768 on ours, 800x600 on QEMU's. |
| `bcm2835_vchiq ... failed to set channelbase`, `Could not initialize vchiq platform` | ours | `VCHIQ_INIT` answers failure by design (RD1); QEMU's log has no `bcm2835_vchiq` line before user space. |
| `raspberrypi-exp-gpio ... Failed to get GPIO`, `reg-fixed-voltage cam1_regulator ...`, `leds-gpio leds ...` | QEMU | QEMU's mailbox does not answer the GPIO expander's tags, which ours answers (RD1). |
| `platform leds: deferred probe pending ... led-act` | ours | The activity LED is on the firmware's virtual GPIO, a tag ours does not answer (RQ1). |
| `bcm2835-aux-uart ... unable to register 8250 port` and its probe error | QEMU | QEMU's `-append` replaces the tree's `bootargs` and their `8250.nr_uarts=1`; our stage keeps them, and adds the port where a tree lacks it (RF6). |
| `serial serial0: tty port ttyAMA1 registered` | QEMU | The Bluetooth node on the PL011, which our stage turns off (RF6: no radio). |
| `mmc-bcm2835 ...mmcnr: ...` | QEMU | The radio's SDHCI, which our stage turns off (RF6). |
| `CPU features: ... kernel page table isolation ...` | ours | Our stage writes `kaslr-seed` as the board's firmware does, so KASLR and KPTI are on; QEMU's tree has no seed. |
| `kvm [1]: ...` | both | QEMU enters the kernel at EL2 and brings up KVM; ours enters at EL1 (RK2). |
| `CPU features: detected: PMUv3`, `32-bit EL0/EL1 Support`, `hw perfevents: ...` | QEMU | QEMU's cortex-a53 has the PMU and AArch32; our model has neither (RK2). |
| `EXT4-fs (mmcblk0p2): mounted filesystem`, `orphan cleanup` | QEMU | QEMU mounts the root before init; ours mounts it from `initramfs8` after the end of the compare (RF4). |
| `Internal error: synchronous external abort`, `Hardware name: ...` | QEMU, `pi3aplus` | QEMU's `raspi3ap` aborts on the ASB it does not map; ours answers it. |
| `bcm2835-power ... ASB register ID`, `sdhost-bcm2835 ... loaded` | ours, `pi3aplus` | Lines after QEMU's `raspi3ap` stopped. |

`bcm2835-power: ASB register ID returned 0x00000000` is the same on both
`raspi3b` and ours: neither models the ASB's ID, so the power domains
driver does not register. RC9 (#1386) names the ASB's bridge for B2; B1
has the same register block at 0x3f00a000 and is not changed here.

#### BCM2837 power domains and activity LED (card #1565)

The B1 board now maps the ASB at `0x3f00a000`. Linux reads the bridge ID
`0x62726467` at offset `0x20`. The power manager acknowledges domain
power-up and memory repair as soon as the guest requests them. The
mailbox accepts `SET_GPIOVIRTBUF` (`0x00048020`) and returns zero to
acknowledge the guest-owned virtual GPIO buffer.

On helios at `adad36f2b`, the
`raspberry_pi_os_lite_reaches_agent_ready_on_the_pi_3b` S1 test read these
lines from the Raspberry Pi OS Lite guest's `dmesg`:

```text
[    2.490491] dwc_otg 3f980000.usb: DWC OTG Controller
[    2.777476] bcm2835-power bcm2835-power: Broadcom BCM2835 power domains driver
```

The log had no ASB ID error or deferred probe for the power domains,
USB controller, virtual GPIO or activity LED. The guest also exposed
`/sys/class/leds/ACT/brightness`. The test checks that this attribute is
readable because a successful GPIO LED probe is silent in the kernel log.
The test passed, including snapshot save and restore, reboot and clean
power-off. Cargo reported 1 passed and 0 failed in 228.15 s.

### RO2: the lockstep of Raspberry Pi OS Lite on `raspi3b`

The window method of C13b (`VMLAB_HV_A64_WINDOWS`, `a64_window_lockstep`)
exists for `virt` only: both its writer and its leader put RAM at
0x4000_0000, where the Pi 3B's RAM starts at 0 and the guest's page tables
name those addresses. So, as the leader's decision of round 2 says for that
case, the run is the longest stretch from the kernel's first instruction
that fits in about two hours: `just raspi3b-sd-lockstep` with QEMU's
`raspi3b` leading at EL1 on one CPU, the image as its SD card, the tree
QEMU hands over, `--until login: --max-instructions 3400000000`, and
`--past-missing 0`: every device the leader reads is now in our machine
(RC11 ran past the RNG, the DWC2 and the thermal sensor).

Result, run 3 (commit `39947a1c`): **no CPU
difference in the 1,729,015,184 instructions from the kernel entry** (0.53
million a second, 54 minutes), through the probes of every driver, the
root's mount from SDHOST (RC11's end point, about 1.72 billion), `Run
/sbin/init`, and the first instructions of user space. The run ends there,
at the first CPU difference:

- **D1, after 1,729,015,185 instructions**, at the `ERET` that returns to
  `/sbin/init`'s dynamic loader after its third exception (a data abort,
  `ESR_EL1` 0x96000045, a translation fault at level 1 on a store, which
  both CPUs took): QEMU takes an instruction abort on the return address
  (`ESR_EL1` 0x82000007, a translation fault at level 3, `FAR_EL1` the
  return address), and our CPU runs the instruction there without a fault.

Run 4 (the same commit and inputs, `--resync 4`) met D1 at
1,729,020,815 instructions (the loader's addresses differ with the RNG's
words that each run's leader reads) and four more differences in the next
9 million instructions: three more instruction aborts that the leader takes
and ours does not (after a `BL`, a `BL` and a `BLR` into code pages that the
loader had not run yet), and one load that reads other data (`LDP`, x0
0xcccc_cccc_cccc_cccc against the leader's 0xaec0_0000_0401). After a
resync our CPU takes the leader's registers but not what the leader's
kernel wrote while it handled the abort that ours did not take, so
differences 2 to 5 follow from D1 and say nothing of their own.

**The reason of D1 was not settled here.** Card #1570 settled it, in
the section after this one: it is a fault of the harness, not of our CPU,
and the next paragraph's guess is wrong. The RAM of both sides is the same up
to D1 (every store is compared, and what the leader's SD card wrote is
adopted), so at the return the leader's walk finds the code page's level-3
entry invalid, and our CPU reaches the page through a translation it holds
from before. A CPU may keep a translation until the guest invalidates it,
and QEMU drops its TLB more widely than the architecture asks; whether
the kernel's handling of the abort includes a TLB invalidation that ours
does not honour, which would be our fault, needs the trace of that
handler. The run kept `last-instructions.txt` (its 4,096 instructions end
inside user space, after the handler). The next step is a run that keeps
the TLB maintenance and the translation of that address from the
`/sbin/init` exec onward.

Runs 1 and 2 do not count: run 1 had the recipe's arguments wrong (it
started no lockstep), and run 2 died after 1.28 billion instructions when
the shared disk of helios was full (exit 101, the same minute as the
`ENOSPC` of the RO4 run).

### RO2: the reason of D1 (card #1570)

Measured on helios on 2026-12-03. D1 is a fault of the lockstep harness.
It is not a fault of our CPU, and QEMU does not drop more of its TLB than
the architecture asks.
`a64_boot_lockstep` compares the state before each instruction of the
leader's stream. An instruction abort at the fetch of an instruction gives
no record of that instruction: the record after the `ERET` is the first
instruction at the vector. Our CPU had run the `ERET` and had not fetched
at the return address yet. It takes the same abort at its next fetch.
`a64_window_lockstep` already steps our CPU once for such an exception
(card #1526). The boot lockstep did not, because the kernel's boot up to
user space has no instruction abort.

The trace. `--tlb-trace 'Run /sbin/init'` (new, with `trace=` on
`just raspi3b-sd-lockstep`) keeps every `TLBI`, every write of TTBR0_EL1,
TTBR1_EL1, TCR_EL1 and CONTEXTIDR_EL1, every `ERET` and every exception
of our CPU from the moment our serial log holds the text. At each CPU
difference it writes the walk of our PC in our RAM and our TLB entry for
it. Run 2 of this card (commit `b424fba0`, `--resync 4`, the same inputs
as run 3 above) started the trace at 1,726,349,312 instructions and met
D1 at 1,729,015,044:

| Instructions | PC | Event |
|---|---|---|
| 1,728,664,991 and 1,728,664,994 | `0xffffffc08004d018`, `…d024` | `MSR TTBR0_EL1`: the exec switches to the new address space, TTBR0 0x2fdd000 under ASID 2 (TTBR1_EL1 0x2_0000_015d_8000, TCR_EL1.A1 set) |
| 1,728,674,205 and 1,728,675,206 | kernel | the only two `TLBI` after the exec, ASID 2, the pages 0x7f_ffff_f000 and 0x7f_ffe0_0000 at the top of the address space, where the exec puts the stack |
| 1,728,692,540 | `0xffffffc080e65df0` | data abort from EL1 (`ESR_EL1` 0x96000045: EC 0x25, a store, translation fault at level 1), `FAR_EL1` 0x55_857f_00a0: the kernel's store into the new program |
| 1,728,800,557 | `0xffffffc080e65df0` | the same, `FAR_EL1` 0x7f_b315_dbe4, in the loader's image |
| 1,729,015,044 | `0xffffffc080012288` | `ERET` to 0x7f_b313_82c0 at EL0: the loader's first instruction |

At D1 our TLB (ASID 2) and our fast TLB hold no entry for 0x7f_b313_82c0,
and the walk of our RAM finds the level-1 descriptor at 0x2fddff0 and the
level-2 one at 0x280ecc0 valid and the level-3 one at 0x280f9c0 zero. The
loader's first code page is not mapped yet. The kernel maps it on demand
after the fault, so the abort that the leader took (`ESR_EL1` 0x82000007,
`FAR_EL1` the return address) is the abort that our CPU takes at its next
fetch. This also corrects run 3's description above. The exception before
the `ERET` was the kernel's own store into the new process (EC 0x25, from
EL1), not a fault of the loader. And our CPU did not run the instruction
at the return address. Differences 2 to 4 of run 4 above are the same
case: a `BL` or a `BLR` into a code page that is not mapped yet.

Difference 5 of run 4 (an `LDP` that read x0 0xcccc_cccc_cccc_cccc) is a
second fault of the harness. In run 2 of this card the same `LDP` (at
1,738,037,451 instructions) loads 16 bytes from 0x1680ff8, so its bytes
span two pages. The stream gives one physical address, that of
the first byte. The adoption of the leader's loads (what its SD card wrote
into RAM) wrote all 16 bytes from that address into our RAM, so the second
half went into the next physical page. Our CPU read the second half from
the physical page of the next virtual page, which only the leader's SD card
had written.

The fixes, in `a64_boot_lockstep` only:

- An exception of the leader at a fetch: when the stream has an exception
  from our CPU's PC and the next record is elsewhere, our CPU steps once
  before the compare and takes it, as the window lockstep does.
- A load that crosses a page: the bytes in the first page are adopted at
  the stream's address. The bytes in the second page go to the physical
  address of the next page as our CPU's translation of its own load gives
  it. Our CPU runs the load again from the state before it when that
  changed our RAM.
- A load of the leader from a device of our machine is led as a device
  read. QEMU's `raspi3b` has no ASB at 0x3f00_a000 and reads 0 there as
  memory, where our power manager's ASB answers its ID 0x6272_6467 (card
  #1565). Our RAM for the adoptions ends at 0x3f00_0000 on the Pi 3B,
  where its peripherals start inside its 1 GiB. Before this, the adoption
  wrote the leader's 0 into our ASB.

Nothing changed in the CPU, so there is no unit test of a `TLBI` or an
ASID case. The CPU crate has one new read-only accessor for the trace
(`Cpu::tlb_entry`).

RO2 past D1. Run 3 of this card (commit `6d448758`, the first two fixes,
`--resync 4`):

- A difference at 1,710,734,978 instructions: the ASB read above, during
  the probe of the GPIO expander. This is a device difference. The third
  fix leads it.
- No CPU difference from there through D1 (1.729 billion), the loader,
  `systemd 257` and its first-boot steps, up to 2,106,147,657
  instructions. That point is about 2.19 s of guest time, after the line
  `bpf-restrict-fs`.
- At 2,106,147,657 the guest's kernel restarts the machine: the restart
  handler writes 0x5a00_0020 (full reset) to `PM_RSTC`. The log gives no
  reason before that. QEMU resets at that write, and its next record is
  its CPU at the reset (PC 0, every register 0). Our power manager resets
  when its watchdog runs out, 10 ticks later, as the board does
  (`bcm2835/pm.rs`). So this is a device difference by design, not a CPU
  difference. After the resync both machines ran the second boot in
  lockstep to 2.55 billion instructions. I stopped the run there: the
  second boot repeats the first.

Run 4 of this card, on the last commit (`705cb6bd`, all three fixes,
`--resync 1 --max-instructions 2200000000`, 4,385 s at 0.50 million
instructions a second), had **one CPU difference in 2,200,000,000
instructions**: the restart at 2,110,215,923 instructions. That count
differs from run 3 because each run's leader reads other words from the
RNG. The ASB read became a device finding (one read of page 0x3f00_a000).
Our CPU took 91 exceptions at a fetch where the leader took them, D1
among them. 30 loads that crossed a page ran again after the adoption of
their second page. After the resync the second boot ran in lockstep to
the limit. So the stretch from the kernel entry with no CPU difference is
now 2,110,215,922 instructions. It ends at a reset of the machine, which
the boot lockstep does not follow, and no longer at D1.

What these runs do not prove is the same as for the other boot runs. The
moment of an interrupt and its handling follow the leader, and so do the
devices and their DMA.

### RO7: the manual boot checklist

The items of RO7 that a machine can check run in `ci::hv-gate` on all six
boards (the RO4 test above): 1, 2, 3, 4 (the lease), 5 (the keys), 6
(`/proc/cpuinfo`; `vcgencmd` with RC9's tag), 7, 8, 9 and 10. The Pi 3B
desktop-image case captures Raspberry Pi Desktop on X through the firmware
framebuffer (item 3). It moves the USB pointer onto a blue target and checks
that the captured pointer appears over it and that a click turns it green
(item 5). See the card #1572 results in `RC9-REPORT.md`. The remaining
manual check is `apt update` through a lab's NAT.

### RO2 in windows: Raspberry Pi OS Lite on `raspi3b` and `raspi4b` (card #1526)

The window method of C13b now runs on the Raspberry Pi machines, whose RAM
starts at 0 (`oracle::window::Layout`). The leader is QEMU's `raspi3b` or
`raspi4b` with no firmware and no kernel, its CPUs at EL2 (`has_el3=off`),
with no PMU, and their reset address at the prelude (`rvbar`). The prelude
is loaded into RAM at 0x3ef0_0000, the top MiB below 0x3f00_0000 of the
VideoCore's memory (`gpu_mem`, 0x3c00_0000 up, where the framebuffer
starts at the bottom), and our RAM is loaded around it. The follower's RAM
holds the same prelude at the same place. CPUs 1 to 3 each set a word of
the prelude's data, send an event and park in `WFI`. CPU 0 waits in `WFE`
for the three words, clears them, and then sets the window's registers as
on `virt`. The window file has a `ram` line with the RAM base (a file without one is
of `virt`), and the writer in `vmlab-hv-vmm` takes the RAM region that
holds 0x4000_0000, else the one at 0. The unit tests run the Pi prelude on
our CPU from RAM at 0: a secondary CPU parks, and CPU 0 enters the window
with its core and vector registers.

The boots: our `pi3b` (1024 MiB) and `pi4b` (2048 MiB, the RAM of QEMU's
`raspi4b`) at one vCPU booted the pinned Raspberry Pi OS Lite
(`scripts/raspi-images.sh`) through the firmware stage, on a qcow2 overlay,
with no display, NIC or agent port, and with
`VMLAB_HV_A64_WINDOWS=<dir>,1000000000,1000000000,40`. Each boot wrote
25 windows, one every 10^9 instructions, up to the login on the serial
console (138 s and 161 s). One vCPU, so that no other CPU writes RAM while
vCPU 0 copies it.

A difference from RO4: at one vCPU our `pi3b` stops in the initramfs at
the probe of the SD card and the USB hub. It stops there with no window
written too. At four vCPUs the same image reaches the login in 64 s.
So the window boots ran a copy of the image with `dwc_otg.fiq_enable=0
dwc_otg.fiq_fsm_enable=0` added to `cmdline.txt`, with which the one-vCPU
boot goes on. This is a separate fault of our machine: the
`dwc_otg` FIQ on one CPU. Card #1571 reproduced it with the pinned image
and its default command line. The serial log stopped at the first hub
control transfer and reported an RCU stall in the USB hub worker.

The DWC2 raises GPU interrupt 9, which the legacy controller sends
through the ARM-local controller as the USB FIQ. When the fast handler
defers a channel, it masks the channel in HAINTMSK and wakes the normal
IRQ handler through MPHI. The DWC2 model left GINTSTS.HCHINT asserted
after the mask write, even though no unmasked channel remained pending.
On one core the FIQ could keep preempting the work it had just deferred.
Recomputing HCHINT on each HAINTMSK write lets the line drop immediately
and lets unmasking a still-pending channel raise it again. The original
channel status is retained until the guest acknowledges it. Snapshot
restore recomputes HCHINT from the saved channel state and masks. The
device test covers both mask transitions and a stale saved HCHINT. S1
checks the serial login with one vCPU and the default command line on
the Pi 3B.

The one-vCPU Pi 4B boot enumerated its VL805 USB devices and mounted the
root filesystem before stalling in the BCM2711 RNG200 driver's warm-up
poll. That driver writes 0x7fff to RNG_CTRL and polls the total bit count
at offset 0x0c until it exceeds 16. The model only starts the generator
when the low 13 bits equal 1, so the bit count remains zero with that
configuration. The Pi 4B reached the same point before and after the
DWC2 change.

Card #1577 fixed the RNG200 enable check in `dd942686c`. Bits 12:0
form the enable field. The Raspberry Pi kernel sets the field to
`0x1fff` and the divider in bits 14:13 to 3, yielding `0x7fff`.
The device test checks that the first read of the total bit count after
this write exceeds 16.
[Raspberry Pi kernel driver](https://github.com/raspberrypi/linux/blob/rpi-6.12.y/drivers/char/hw_random/iproc-rng200.c)

Card #1579 verified the fix on helios at `7843a9017`. The pinned
`2026-10-06-raspios-trixie-arm64-lite` image booted on a Pi 4B with
2048 MiB and one vCPU. The test used the firmware stage, a qcow2 overlay
on the published image and the default image command line, with no NIC
or agent port. The serial log showed one active CPU, RNG200 registration
and the login prompt on `ttyAMA0`. The S1 test
`raspberry_pi_os_lite_reaches_login_on_the_pi_4b_with_one_vcpu`
passed in 107.40 s, including shutdown over the control socket.

The lockstep: `just tcg-a64-window-lockstep <dir> 0 20000000 cortex-a53
raspi3b` (and `raspi4b`), 20 million instructions a window at most, JIT on,
the example built at `48a5dbca` and `vmlab-hv` at `79ea3885` (the writer is
not changed after it).

| Window | Instruction of the boot | Where in the boot (`pi3b`) | `pi3b`: compared, exceptions (at a fetch), ended at | `pi4b`: compared, exceptions (at a fetch), ended at |
|---|---|---|---|---|
| 0 | 1e9 | kernel init, before the console | 20,000,000, 0, budget | 20,000,000, 0, budget |
| 1 | 2e9 | the driver probes (USB, 3.7 s) | 20,000,000, 6,681, budget | 20,000,000, 6,415 (36), budget |
| 2 | 3e9 | the initramfs, the root's mount (8.1 s) | 43,260, 0, device | 5,421,591, 342 (44), device |
| 3 | 4e9 | the switch to the root, deferred probes | 7,374,474, 126, device | 20,000,000, 102, budget |
| 4 | 5e9 | systemd starts (17 s) | 9,660,945, 1,094 (1), device | 8,815,884, 454, device |
| 5 | 6e9 | journald (21 s) | 3,388,904, 55, device | 6,078,966, 645 (29), device |
| 6 | 7e9 | the root's resize (25 s) | 20,000,000, 110, budget | 2,174,770, 212 (27), device |
| 7 to 22 | 8e9 to 23e9 | the units of systemd (their output goes to tty1) | 200,624,870 in 16 windows | 253,946,745 in 16 windows |
| 23 | 24e9 | the getty | 20,000,000, 65, budget | 20,000,000, 74, budget |
| 24 | 25e9 | at the login | 20,000,000, 189, budget | 20,000,000, 182, budget |

The `pi4b` boot is slower in guest time, so its windows 2 to 6 are a little
earlier in its boot than the row says, and its login came after window 22.

Result of run 2: **no CPU difference** in the 50 windows. On `raspi3b`,
321,092,453 instructions were compared in 752 s, with 11,422 exceptions
(65 at a fetch) and 836 counter and timer reads taken from the leader. On
`raspi4b`, 376,437,956 instructions in 905 s, with 16,732 exceptions (356
at a fetch) and 928 reads taken from the leader. That is 697,530,409
instructions in all, in the kernel and in user space. Each board has 14 windows that ended at the budget and 11 that ended at a
device access, which the follower cannot serve. The instruction aborts
that the leader took at a fetch were all taken by our CPU too, including
those of user space after the first exec. RO2's D1 above, an instruction
abort that QEMU takes and ours does not, did not appear in any window.
That does not settle D1, which comes after a data abort of `/sbin/init`'s
loader at one point of the boot.

Run 1, with a prelude that only parked CPUs 1 to 3, had 6 differences:
`raspi3b` windows 8, 14, 15 and 21, and `raspi4b` windows 10 and 17. Each
came 15,000 to 23,000 instructions into its window, at a varying count
when a window was run again. Each time the leader's record was a CPU at
its reset: PC 0x3ef0_0000, every register 0, EL2h. QEMU logged no reset
(`-d cpu_reset`). QEMU first ran a parked CPU that far into the window,
and the plugin's stream carried that CPU's record in place of CPU 0's.
`a64_boot_lockstep` notes the same of CPU 1 for `raspi4b`. With the
prelude above, the three CPUs have run their last instruction before CPU
0 leaves the prelude, which the follower skips. The six windows run with
no difference in run 2.

What the windows do not prove is as for C13b: the moment and the handling
of an interrupt, the devices and their DMA, and the code next to a device
access. That leaves 11 of the 25 windows of each board short. Here those
come from the kernel's writes to the interrupt controller and the timers,
and from reads of the SD host.

## Measurements

- **Speed (the bench pin of #1205).** Not measured. `bench/run.py
  --backend vmlab-hv --arch aarch64 --vcpus 1 --suite boot --guest
  debian-13 --repeats 3 --cpus 14-15,30-31` with the "before" binary
  (`e338e08c`, `next` at the start, built under `b1387/next`) refused to
  start: `need 1 VM slots; running project VM PIDs` (other cards' VMs on
  helios). The `virt` path does not run the changed code: the emulator,
  the GIC and the xHCI are unchanged; `UsbDevice::resume_ports` is a no-op
  default that only the DWC2 calls; `Controller::snapshot` runs only in a
  snapshot. The leader accepted the speed pair as skipped in round 2 for
  that reason. The mini UART's transmit FIFO of round 2 runs on the
  Raspberry Pi machines only.
- **The boots of RO4** (above): 43 to 51 s to the login, 40 to 54 s from
  the keys to the second login (round 1, no display, no NIC); 73 to 91 s
  to the login and 79 to 94 s to agent ready (round 2, with the
  framebuffer, the NIC and the first-boot files, two machines at a time).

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
| RG7 for B1 | Holds: S1 snapshot tests on the six boards (online, offline, the debug port) in `just ci::check`, and a snapshot during a copy on each board in `ci::hv-gate`. |
| The vmlab side for B1 | Built: the six boards resolve and describe, with snapshots, in `just ci::check`. |
| RO4 per board | Holds for Raspberry Pi OS Lite on all six boards to agent ready, in `ci::hv-gate` (8 passed). The desktop image and Ubuntu are RC13b (#1394). |
| RO3 per board | Holds: our side on all six in the test; the QEMU side on `raspi3b` and `raspi3ap` over the kernel's own boot, every difference allowed with its reason. QEMU has none of the other four boards. |
| RO2 | The longest stretch from the kernel entry, as the leader decided where the window method does not reach: 1,729,015,184 instructions with no CPU difference, to the first instructions of `/sbin/init`; then D1 (an instruction abort that QEMU takes and ours does not). Card #1570 found that D1 is a fault of the harness (a fetch abort has no record of its own) and fixed it. Its run 4 went past D1 with no CPU difference to the guest's restart at 2,110,215,923 instructions, where QEMU resets at once and our power manager after its watchdog (a device difference by design). In windows (card #1526): 25 windows of each of `raspi3b` and `raspi4b`, from the kernel's init to the login, 697,530,409 instructions with no CPU difference. |
| RO7 per board | The items a machine can check are automated in `ci::hv-gate` and hold on all six; the run by a person comes before B1 is called done. |
| Speed before and after (#1205) | Skipped, accepted by the leader: the changed code does not run on the `virt` path. |

## Left for later cards

Card RC13b (#1394): Ubuntu on group B1 (the upstream `dwc2` driver that its
`dtoverlay=dwc2` selects, in OTG mode, on our DWC2) and Raspberry Pi OS
with desktop (done: `RC13b-REPORT.md`; the model needed no change, the
`dwc2` lines were only missing from the serial console). The virtual GPIO
tag of the activity LED and the ASB ID of the BCM2837 power manager are
done in card #1565, above. `vcgencmd`'s tag 0x30080, which RC9 brings.
The RO7 checklist by a person. RO2 past its stretch: a window method for
the Raspberry Pi machines, whose RAM starts at 0 where the windows of C13b
put it at 0x4000_0000 (done by card #1526, above). The reason of D1 (done
by card #1570, above).
