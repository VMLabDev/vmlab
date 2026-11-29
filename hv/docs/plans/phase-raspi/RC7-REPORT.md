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
  reach. The core needed no change: RG4 is a placement of the existing
  controller, not a new split of it.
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
  `virt`; a Raspberry Pi is a `Virt` and has it without a change.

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

RESULTS_S1

### RO4 for the three boards

RESULTS_RO4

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

## Measurements

RESULTS_BENCH

## Shared interfaces changed

- `vmlab-hv-proto`: `RaspiBoard::Pi400` and `RaspiBoard::Cm4` (serialised
  `"pi400"` and `"cm4"`).
- `vmlab-hv-devices`: `BoardInfo::power_off_pin`, `Property::save`,
  `restore` and `take_power_off`, `Framebuffer::save` and `restore`,
  `property::CM4_EXPANDER`, and `Snapshot` on the devices of `bcm2835`.
- `vmlab-hv-firmware`: `Model::Pi400` and `Model::Cm4`, `otg_mode` among
  the honoured keys, and the test tree has the two USB hosts.
- `vmlab-hv-tests` depends on `vmlab-hv-firmware` (a workspace dependency)
  for the boot partitions that the S1 test builds.

## Status of the proofs of RC7

STATUS_TABLE

## Left for later cards

RC8 declares the two boards in vmlab (RV1). Ubuntu on a CM4 has no USB
host until the DWC2 of RC12 and the overlays of RC18. The CM4's PCIe host
reports its link up with nothing behind it, where a real CM4 with an empty
slot reports the link down; the kernel finds no device either way. The
snapshots of the Pi 3B are RC13's.
