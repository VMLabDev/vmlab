---
slug: phase-raspi-rc7
kind: verification
created: 2026-11-29
card: 1330
---

# RC7 of phase raspi: the Pi 400 and the CM4, snapshots and reset

The verification report of row RC7 of `DESIGN.md`. The codes are those of
the design. Every number is *measured* on helios on 2026-11-29 unless it
says otherwise.

## What the card built

- **The two board tables** (`vmlab-hv-proto` `RaspiBoard::Pi400` and
  `RaspiBoard::Cm4`, `raspi.rs`, the firmware stage's `Model`). Both are
  group B2: the map, the devices, the CPU and the counter of the Pi 4B.
  - Pi 400: 4 GiB only, revision `c03130` (a 1.0 made by Sony UK, type
    0x13), the tree `bcm2711-rpi-400.dtb`, the filters `[pi4]` and
    `[pi400]`, the VL805 behind the PCIe host as on the 4B, and its
    `gpio-poweroff`: a rise of pin 5 of the firmware's GPIO expander
    (`GLOBAL_SHUTDOWN`, `gpios = <&expgpio 5 0>` in its tree) ends the
    machine as a power-off.
  - CM4: 1, 2, 4 or 8 GiB, revisions `a03140` to `d03140` (type 0x14),
    the tree `bcm2711-rpi-cm4.dtb`, the filters `[pi4]` and `[cm4]`, the
    expander's eight outputs, the PCIe host with nothing behind it (a CM4
    on an IO board with its slot empty), and no VL805.
  - A RAM size the board is not made with is refused, naming the sizes
    (Q6).
- **The MMIO xHCI front end of the CM4** (RG4). The CM4 tree has
  `xhci@7e9c0000` (`generic-xhci`) under `/scb`, which the `ranges` of
  `/scb` put at `0xfe9c_0000`, 1 MiB, SPI 176, and the DWC2 at
  `usb@7e980000`; both are disabled. The machine puts the xHCI core that
  the VL805 uses at that address with its keyboard and tablet: its
  registers through the core's own `BusDevice`, its interrupt the line of
  the tree, driven as the INTx of a function whose MSI-X the guest cannot
  reach, and bus mastering on, which no guest can turn on without a
  command register (`XhciController::as_platform_device`). RG4 is a
  placement of the existing controller and that one flag, not a new split
  of it.
- **The CM4's PHY** answers at MDIO address 0, where its tree has it
  (`ethernet-phy@0`); the 4B's and the 400's at 1
  (`Genet::set_phy_address`).
- **`otg_mode`** in the firmware stage. The `config.txt` of Raspberry Pi
  OS says `otg_mode=1` under `[cm4]`, with the comment "Enable host mode on
  the 2711 built-in XHCI USB controller". On a CM4 the stage turns
  `xhci@7e9c0000` on and leaves `usb@7e980000` off, and logs it. Without the
  key both stay off. On a 4B or a 400 the key is named and not applied:
  their USB host is the VL805. Ubuntu's `config.txt` asks the CM4 for the
  DWC2 in host mode instead (`dtoverlay=dwc2,dr_mode=host`), which needs
  the DWC2 of RC12 and the overlays of RC18: Ubuntu on a CM4 has no USB
  host yet.
- **RG7 for B2: snapshots.** Every device of the B2 machines keeps a
  snapshot section: the system timer, the mailbox with the property
  channel (what the guest set through the tags, the expander, the
  framebuffer's mode, buffer and palette, and the command line and memory
  split of the boot), the DMA engine, the power manager with its
  watchdog, the aux block with the mini UART, the RNG200, the radio's
  SDHCI, the four register files, and the PCIe host with its MSI
  controller and SerDes, beside the sections that existed (the EMMC2 with
  its card, GENET, the xHCI, the GIC, the PL011, the CPUs and the
  counter). Each section starts with a magic of the device and the
  version of its layout, and a restore checks it against what the device
  can hold. The SD card carries the machine state of an online snapshot
  (`vmstate = true`), as any qcow2 disk does. The Pi 3B still refuses a
  snapshot, naming RC13.
- **Reset in place** was RC3's (RF9); the CM4's xHCI joins the reset of the
  machine. **The debug port** of an emulated machine is the one of
  `virt`; a Raspberry Pi is a `Virt` and has it without a change: the S1
  test pauses the machine through it, reads guest RAM and the registers of
  a CPU, and resumes it.

## Sources read

RS3: the device trees `bcm2711-rpi-4-b.dtb`, `bcm2711-rpi-400.dtb` and
`bcm2711-rpi-cm4.dtb` of `raspberrypi/firmware` at the commit of RM1, read
as data with a Python reader of the standard library (the nodes, `/scb`'s
`ranges`, `xhci@7e9c0000`, `usb@7e980000`, `gpio-poweroff`, the expander's
`gpio-line-names`). The `config.txt` fixtures of the two images (RU7). The
public documentation of `config.txt` (the filters, `otg_mode`) and of
revision codes, *from memory*. No QEMU source and no Linux source was read
(QEMU has no Pi 400 and no CM4, RM2). No file under `target/arm` was read
(X1).

## The proofs of the row

### S1: snapshots on each board, online and offline

`vmlab-hv-tests/tests/s1_raspi_snapshot.rs`, one test per board, in
`just ci::check` (it needs no host assets). A program of ours boots from a
qcow2 SD card through the firmware stage: the board's own tree name, a
`cmdline.txt`, the program as `kernel8.img`. It prints the revision and the
command line that the mailbox gives, then counts the bytes that arrive on
the console in a word of RAM and echoes each count.

- Online: three bytes (`123`), `snapshot_save`, two bytes (`45`),
  `snapshot_load`, three bytes: `456`. The count goes on from the save.
- Offline: the machine stopped, a disk-only snapshot of the card
  (`vmlab_disk::ops::snapshot_create`), a new `cmdline.txt` written over
  the card, a boot that prints it, a `snapshot_load` of the disk-only
  snapshot refused (`snapshot_incompatible`, "an offline snapshot"), the
  machine stopped, the snapshot applied, and a boot that prints the first
  command line again; the online snapshot is still on the card and loads
  into that boot.

The revisions that the program reads: `00b03115` (Pi 4B, 2 GiB),
`00c03130` (Pi 400, 4 GiB), `00b03140` (CM4, 2 GiB).

On helios, a debug build: `cargo test -p vmlab-hv-tests --test
s1_raspi_snapshot`, 3 passed in 21.2 s (commit `c06d5ba3`).

The same proof with the image (`s1_raspi_firmware.rs`, the three tests
`raspberry_pi_os_lite_comes_back_from_an_online_snapshot_on_*`, outside
`just ci::check`: the image is fetched): Raspberry Pi OS Lite at its login
on each board is saved online, the getty is given a name and asks for the
password, the snapshot is loaded, and the getty is back at its prompt and
asks for the next name's password. Release build, commit `b86ccecc`, three
passed:

| Board | To the login (s) | `snapshot_save` (s) | `snapshot_load` (s) |
|---|---|---|---|
| Pi 4B | 63.7 | 0.6 | 1.9 |
| Pi 400 | 64.7 | 1.1 | 2.4 |
| CM4 | 50.1 | 0.5 | 1.5 |

The 4B and the 400 ran at the same time, the CM4 beside the CM4's RO4
test, with the load average of helios at 22 (32 CPUs).

### RO4 for the three boards

`s1_raspi_firmware.rs` boots the unmodified Raspberry Pi OS Lite of RC3
(`2026-10-06-raspios-trixie-arm64-lite`, pinned by `scripts/raspi-images.sh`)
on each board through the firmware stage, with no kernel and no tree from
outside, to the serial login; then Alt+SysRq+B on the USB keyboard
reboots it from inside, the stage runs again, and the second boot reaches
the login. Each board loads its own tree and its kernel prints its own
model. `just raspi-s1-firmware`'s inputs, a release build, on helios:

| Board | Commit | To the login (s) | Back in the kernel after the keys (s) | Second login after the keys (s) |
|---|---|---|---|---|
| Pi 4B | `c06d5ba3` | 42.6 | 3.8 | 42.3 |
| Pi 400 | `c06d5ba3` | 49.7 | 4.3 | 57.9 |
| CM4 | `b86ccecc` | 50.6 | 3.3 | 42.8 |

On the CM4 the stage logs `tree: otg_mode=1: /scb/xhci@7e9c0000 is the USB
host`, the kernel binds `xhci-hcd fe9c0000.xhci` (`irq 28, io mem
0xfe9c0000`), and the keyboard and the tablet enumerate behind it: the
reboot's keys arrive there.

Finding: the first CM4 run stalled 200 s after `Run /init` (udev waited
for its settle timeout) and enumerated no USB device. The xHCI core runs
its rings only while the bus master bit of its PCI command register is
set, and behind the MMIO front end no guest can set it.
`XhciController::as_platform_device` keeps memory decoding and bus
mastering on, across a reset too; the second run is the one above.

RO4 with the agent (RV2's first-boot files) is RC8's and RC9's: this card
reaches the login. Ubuntu Server on the 4B is RC3's run; Ubuntu on the
400 and the CM4, and the desktop image, are RC9's.

### Unit tests

- `bcm2835/snapshot_tests.rs` (6), `framebuffer.rs` (1), `property.rs`
  (2): each device comes back as it was saved into a new device of the
  same machine and refuses a section of another device, a truncated one,
  and a state outside what it holds; the power-off pin of a Pi 400.
- `raspi/pcie/tests.rs` (1): the link, the outbound window, a raised and
  unmasked MSI and the SerDes come back.
- `raspi/tests.rs` (3): the revisions and RAM sizes of the two boards, the
  CM4's xHCI where its tree says (and tier T3 there on a 4B), and the
  Pi 400's power-off pin.
- The firmware stage (2): the filters, board types and trees of the two
  boards, and `otg_mode` on each board.
- `usb/tests.rs` (1): a platform xHCI masters the bus, across a reset.
- `nic/genet/tests.rs` (1): the PHY at the address of the board's tree.

## Measurements

- **Speed (the bench pin of #1205).** The aarch64 boot row (`bench/run.py
  --backend vmlab-hv --arch aarch64 --vcpus 1 --suite boot --guest
  debian-13 --repeats 3 --cpus 14-15,30-31`, release builds, the AAVMF
  pair in `VMLAB_HV_FIRMWARE_DIR_AARCH64`), before on `ca5f2d9e` (`next`,
  the base of this card) and after on `689e37e5` (this card's code), one
  after the other on helios. The four rows are in
  `hv/bench/history/aarch64.jsonl`.

  | Workload | Before | After |
  |---|---|---|
  | `boot_to_agent_ready` (s, median of 3) | 48.60 (218.62, 48.60, 34.10) | 36.64 (30.67, 36.64, 80.63) |
  | `boot_mips` (median of 3) | 370.85 (85.86, 370.85, 527.67) | 501.95 (587.53, 501.95, 228.95) |

  The load average was 55.0 at the start of the before row and 16.9 at the
  start of the after row (32 CPUs), with other cards' builds and VMs
  running; each side has one repeat that the load stretched (218.6 s and
  80.6 s). The row does not measure this card: on the `virt` path the card
  changes only the snapshot code, which a boot does not run.

## Shared interfaces changed

- `vmlab-hv-proto`: `RaspiBoard::Pi400` and `RaspiBoard::Cm4` (serialised
  `"pi400"` and `"cm4"`).
- `vmlab-hv-devices`: `XhciController::as_platform_device`,
  `Genet::set_phy_address`, `BoardInfo::power_off_pin`, `Property::save`,
  `restore` and `take_power_off`, `Framebuffer::save` and `restore`,
  `property::CM4_EXPANDER`, and `Snapshot` on the devices of `bcm2835`.
- `vmlab-hv-firmware`: `Model::Pi400` and `Model::Cm4`, `otg_mode` among
  the honoured keys, and the test tree has the two USB hosts.
- `vmlab-hv-tests` depends on `vmlab-hv-firmware` (a workspace dependency)
  for the boot partitions that the S1 test builds.

## Status of the proofs of RC7

| Proof | Status |
|---|---|
| The two board tables, the RAM sizes and the revision codes | Hold: machine and firmware stage unit tests in `just ci::check`. |
| The MMIO xHCI front end for the CM4 (RG4) | Holds: the machine test, and the CM4's RO4 run, whose reboot keys arrive on it. |
| RG7 for B2: S1 snapshot tests on each board, online and offline | Hold: `s1_raspi_snapshot.rs` in `just ci::check`, and online with the image outside it. |
| RO4 for the three boards | Holds to the login and through a reboot from inside, outside `just ci::check` (the image is fetched). |
| Speed before and after (#1205) | See "Measurements". |

## Left for later cards

RC8 declares the two boards in vmlab (RV1). Ubuntu on a CM4 has no USB
host until the DWC2 of RC12 and the overlays of RC18. The CM4's PCIe host
reports its link up with nothing behind it, where a real CM4 with an empty
slot reports the link down; the kernel finds no device either way. The
snapshots of the Pi 3B are RC13's.
