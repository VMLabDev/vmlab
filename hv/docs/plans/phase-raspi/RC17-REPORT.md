---
slug: phase-raspi-rc17
kind: verification
created: 2026-11-30
card: 1425
---

# RC17 of phase raspi: the Pi 500 and the CM5, snapshots, the vmlab side and acceptance (B3)

The verification report of row RC17 of `DESIGN.md`. The codes are those of
the design. Every number is *measured* on helios on 2026-11-30 unless it
says otherwise.

## What the card built

- **The two board tables** (`vmlab-hv-proto` `RaspiBoard::Pi500` and
  `RaspiBoard::Cm5`, `raspi.rs`, the firmware stage's `Model`). Both are
  group B3: the map of RD4, the Cortex-A76, PSCI on `SMC`, the 54 MHz
  counter, RP1 with its GEM, its DWC3 hosts and its `uart0`.

  | Board | RAM | Revision (Sony UK) | Tree the stage loads | Filters | Differences from the Pi 5 |
  |---|---|---|---|---|---|
  | `pi5` | 2, 4, 8, 16 GiB | `b04170` to `e04170` | `bcm2712-rpi-5-b.dtb` | `[pi5]` | |
  | `pi500` | 8 GiB | `d04190` (type 0x19) | `bcm2712-rpi-500.dtb` | `[pi5]`, `[pi500]` | The D0 stepping: the debug PL011 is on SPI 120, not 121 |
  | `cm5` | 2, 4, 8, 16 GiB | `b04180` to `e04180` (type 0x18) | `bcm2712-rpi-cm5-cm5io.dtb` | `[pi5]`, `[cm5]` | The PHY of the GEM is at MDIO address 0 (`ethernet-phy@0`) |

  The trees were compared with `dtc` on helios: apart from the model, the
  GPIO line names, two pin controller sizes and the DMA channels of devices
  that are tier T3, the Pi 500's tree differs from the Pi 5's only in the
  debug PL011's interrupt, and the CM5's in its PHY address and its eMMC
  properties (`broken-cd`, the HS200 and HS400 modes, which an SD card does
  not use). The CM5 loads the tree of the CM5 with eMMC on its IO board, as
  the design names it; the machine's SD card is the card in that slot. The
  `[cm5]` section of Raspberry Pi OS (`dtoverlay=dwc2,dr_mode=host`) turns
  on the SoC's DWC2, which is tier T3; RP1's DWC3 keeps the keyboard. A RAM
  size the board is not made with is refused, naming the sizes (Q6).
- **RG7 for B3: snapshots.** Every device of the B3 machines keeps a
  snapshot section, and a board of B3 takes online and offline snapshots:
  - new sections: the two MIPs (`raspi/mip-0`, `raspi/mip-8`: raised
    vectors, configuration, both masks; a raised level vector drives its
    SPI again at a restore), RP1 (`raspi/rp1`: its configuration space,
    `MSIX_CFG`, the line levels, what waits for an acknowledge, the MSI-X
    table and pending bits, the clocks and the GPIO banks as the words that
    are not 0; a restore signals nothing), the GEM (its registers, the PHY,
    the engines' descriptors, a frame that waits for a buffer; it is
    quiesced while RAM is saved, so no frame lands then), and the globals
    of each DWC3 front end (`raspi/dwc3-xhci`, `raspi/dwc3-xhci1`);
  - existing sections that B3 now registers: the system timer, the mailbox
    with the framebuffer and the RTC, the power manager, both SDHCIs with
    the card, the RNG200, the PCIe host in its BCM2712 form, both xHCI
    cores with the keyboard and the tablet, RP1's `uart0`, the GIC, the
    debug PL011, the CPUs and the counter;
  - the order of a restore puts the MIPs and the host before RP1, and RP1
    before its peripherals;
  - the Pi 5 has seventeen register files of tier T2, several of one kind:
    each is now named by its address (`raspi/regfile-<address>`,
    `RegisterFile::named`). Files of a kind a machine has once keep their
    old section names, so a snapshot of B1 or B2 still loads.

  Reset in place and the debug port are those of `virt`, as on B1 and B2.
- **The framebuffer on B3** (RD7). The Pi 5's refusal of a display is gone.
  The framebuffer of the mailbox sits in the 64 MiB that the stage keeps
  below the first gigabyte (RC14), and `bcm2708_fb` binds it:
  `soc@107c000000:fb: FB found 1 display(s)`.
- **RP1's `uart0` holds its transmit FIFO** (a fix of RC16's agent port,
  found by this card's RO4). The PL011 model is QEMU's: a transmitted
  byte leaves at once, and a byte that the host socket does not take is
  lost. On the agent's port that lost the agent's frames whenever the test
  read the socket slower than the guest wrote: on the desktop image an
  `exec` of `dmesg` never ended, and on the Pi 500 the kernel log came back
  with lines missing. `Pl011::hold_transmit` now makes a byte that the host
  end does not take wait in a transmit FIFO, `FR` reports it (`TXFE`,
  `TXFF`, `BUSY`), the transmit interrupt rises at half full, and the
  raspi poll drains it each millisecond, as the mini UART's FIFO of RC9
  does on B1 and B2. The FIFO is 32 bytes: the tree gives `uart0`
  `arm,primecell-periphid = <0x341011>`, a PL011 r1p5, so Linux's
  `amba-pl011` writes half of a 32-byte FIFO at each transmit interrupt
  without reading `TXFF`. A 16-byte FIFO still overflowed on the 8 GiB
  Pi 500 (its `dmesg` arrived cut to 24,576 bytes). The console PL011s of
  `virt` and of every board keep QEMU's behaviour.
- **The vmlab side for B3** (RV1 to RV5). `board = "pi5" | "pi500" |
  "cm5"` resolve to vmlab-hv's machine of the board instead of a refusal
  naming RC17, with RP1's Cadence GEM as the NIC (`cadence_gem`), the agent
  on com2 (RP1's `uart0`) and the framebuffer. Every board takes snapshots,
  so `Board::raspi` gives a `RaspiBoard` and no longer an `Option`, and
  `Board::delivered_by` and the three refusals that read it are gone. The
  `raspios` and `ubuntu-raspi` profiles need no change. The PRD (§22.6),
  the manual (the `board` rows of the VM and template references, the
  board rules, the profiles) and `CLAUDE.md` say so.

Shared interfaces that changed:

- `RaspiBoard` has two more variants (`Pi500`, `Cm5`), and `stage::Model`
  too, with `Model::is_b3`.
- `vmlab_hv_devices`:
  - `Snapshot` for `Rp1`, `Gem` and `Dwc3`;
  - `Gem::set_phy_address`;
  - `RegisterFile::named`;
  - `Pl011::hold_transmit` and `Pl011::transmit`;
  - `rp1::files::Clocks` and `Gpio` have `saved` and `restore`.
- `raspi::mip::Mip` implements `Snapshot`.
- vmlab: `Board::raspi` returns `RaspiBoard`; `Board::delivered_by` is
  removed; `Board::nic_model` gives `CadenceGem` on B3.

## Sources read

RS3: the trees `bcm2712-rpi-5-b.dtb`, `bcm2712-rpi-500.dtb`,
`bcm2712-rpi-cm5-cm5io.dtb`, `bcm2712-rpi-cm5l-cm5io.dtb` and
`bcm2712d0-rpi-5-b.dtb` of the pinned Raspberry Pi OS Lite image
(2026-10-06), read as data with `dtc` and `fdtget` on helios (the debug
PL011's interrupt, the GEM's PHY node, the SD host's properties, `uart0`'s
`arm,primecell-periphid`, `/soc/fb`), and the image's `config.txt` (the
`[cm5]` section). The public documentation of revision codes and of the
`config.txt` filters (`[pi5]` on the BCM2712 family), *from memory*. The PL011
manual (RS4) for `FR`, the FIFO depths of r1p5 and the transmit interrupt.
Linux's `amba-pl011.c`, *from memory* (RS7, Q2): its transmit loop writes
half a FIFO at a transmit interrupt without reading `TXFF`. No QEMU source
was read: QEMU has no board of B3. No file under `target/arm` was read (X1).

## The proofs of the row

### RG7: snapshots on each board (inside `just ci::check`)

`vmlab-hv-tests/tests/s1_raspi_snapshot.rs` has a test for each board of
B3 beside the nine of B1 and B2: the program of RC7 boots from a qcow2 SD
card through the firmware stage, reaches the mailbox at `0x10_7c01_3880`
and the debug PL011 at `0x10_7d00_1000` (each address in three 64-bit
`mov` words), prints the board's revision and its command line, and counts
bytes on the PL011; online, `snapshot_save`, two bytes, `snapshot_load`,
and the count goes on from the save; offline, a disk-only snapshot of the
stopped card, another `cmdline.txt`, a refused `snapshot_load` of it, the
snapshot applied, and the first command line again; then the debug port
reads the count from guest RAM and a CPU's registers while paused. The
revisions it reads: `00b04170` (Pi 5, 2 GiB), `00d04190` (Pi 500, 8 GiB),
`00b04180` (CM5, 2 GiB). Result on helios, debug build:
`cargo test -p vmlab-hv-tests --test s1_raspi_snapshot -- a_pi_5 a_pi_500
a_cm5`: 3 passed in 42.6 s.

Unit tests, all in `just ci::check`:

- the MIP round trip, its level vector driven again and MIP1 refusing
  MIP0's state (`raspi/mip.rs`);
- RP1's round trip with a pending vector, the line's level and the files,
  nothing signalled at the restore (`rp1/tests.rs`);
- an open GEM restored into a new GEM that receives into the next buffer,
  and refusing a frame while quiesced; the PHY at address 0
  (`nic/gem/tests.rs`);
- the DWC3 globals (`usb/dwc3.rs`) and a named register file
  (`bcm2835/regfile.rs`);
- the held PL011 FIFO: nothing lost while the host end would block, `FR`,
  the interrupt at half full, a write to a full FIFO lost, the FIFO kept by
  a snapshot (`pl011.rs`);
- the firmware stage for the Pi 500 and the CM5: their trees, filters,
  board types and kernels, and RF6 (`raspi/tests.rs` of the firmware);
- the board tables, revisions, RAM sizes and NICs (`raspi/tests.rs` of the
  VMM), and the Pi 500's RAM refused;
- the vmlab descriptions and validation of the three boards
  (`describe.rs`, `validate.rs`).

### RO4 and RO7: the unmodified images to agent ready (in `just ci::hv-gate`)

`vmlab-hv-tests/tests/s1_raspi_b3_acceptance.rs` is the acceptance test of
RC13 for group B3. It boots each image unmodified through the firmware
stage: 4 vCPUs, the board's RAM, a qcow2 overlay 1 GiB larger than the
image, a release `vmlab-hv`. RV2's first-boot files are written into the
boot partition by `support/raspi_first_boot.rs`. The machine has RP1's GEM
on the test's DHCP peer, the agent on RP1's `uart0` (com2) and the
framebuffer as its display. The test runs to the serial login, to agent
ready and through the machine half of RO7. `just ci::hv-gate` runs it with
no change: its image variables are those of RC9. `just raspi-b3-ro4` in
`hv/` runs it alone. Without the images each test skips with a printed
reason.

RESULTS_TABLE

What the test checks on every image and board, by item of RO7:

1. `dmesg` starts with `Booting Linux on physical CPU` and the board's
   `Machine model`, and so does the serial log, unless the command line
   says `quiet` (the desktop's does).
2. The root is `/dev/mmcblk0p2` and the first boot grew it.
3. The serial login; Enter typed on the USB keyboard on RP1's first DWC3
   host brings the getty's prompt back on the framebuffer, read with
   `tesseract`.
4. `eth0` is bound by `macb` and gets the peer's lease.
5. The keyboard's line is in `dmesg`, and a name typed on it reaches the
   getty of tty1, which asks for its password (read off the framebuffer).
   On the desktop, whose tty1 is the display manager's, the framebuffer is
   read and no key is typed.
6. `/proc/cpuinfo` names the board's model and its revision, and `vcgencmd
   get_throttled` answers `throttled=0x0` on all three images.
7. A reboot through the agent runs the firmware stage again and comes back
   to the login and to the agent; a power-off through the agent ends
   `vmlab-hv` with exit 0.
8. A 256 MiB copy runs while an online snapshot is saved; the copy ends
   with the right SHA-256, the snapshot is loaded, and the copy ends again
   with the right sum.
9. The agent answers on the UART that `/chosen/vmlab,agent-uart` names
   (`/axi/pcie@1000120000/rp1/serial@30000`) and runs every command above.
10. `nproc` is 4.

Beside RO7, RV5: `rtc0` is `rpi-rtc` on every image, the board's clock
from the mailbox's RTC tags.

Not automated: `apt update` (item 4) needs a lab with a way out, and the
pointer on the desktop (item 5) needs a person. The run by a person comes
before group B3 is called done, and is not part of this card.

### RO3 and RO5: the log of the guest, without the QEMU side

QEMU has no board of B3 (RM2), so RO3 is our side only (RO5). In each run
above the `dmesg` read through the agent has the line of each tier-T1
device that binds:

- the firmware, both PL011s (`ttyAMA0` at `0x107d001000`, `ttyAMA1` at
  `0x1f00030000`), the SD card's SDHCI;
- the PCIe host's link (`link up, 5.0 GT/s PCIe x4 (!SSC)`), RP1's GEM
  (`Cadence GEM rev 0x00070109`), the framebuffer;
- the keyboard on RP1's DWC3.

No line of a T1 device names an error, fail, timeout or `not found`, except
those of the allow-list, each with its reason:

| Line | Reason |
|---|---|
| `rp1-pio ... failed to contact RP1 firmware`, `probe ... failed with error -2` | RP1's PIO is tier T3 (RD4). Its driver asks RP1's firmware through RP1's mailbox, which is T3 (RC15). |
| `supply vpcie` | The tree gives the PCIe host no regulators. A real board logs the same. |

RO5's CPU proof is RC14's: the ID registers of `cortex-a76` against
QEMU's, inside `just ci::check`, and the lockstep of the same instruction
sets against QEMU's `neoverse-n1` of cards Y3, Y4 and Y8. The Pi 500 and
the CM5 run the same CPU. No Pi 5 log was available as a reference (Q5).

### RO7: the manual boot checklist

The items that a machine can check run in `ci::hv-gate` on all three
boards and the three images (the RO4 test above): 1, 2, 3, 4 (the lease),
5 (the keys), 6, 7, 8, 9 and 10. Left for the person before group B3 is
called done: `apt update` through a lab's NAT, and the pointer on a
desktop.

## Measurements

MEASUREMENTS

## Differences from the board

- The CM5 runs the tree of the CM5 with eMMC on an SD card: the eMMC modes
  of its tree are not used.
- Every board of B3 reports the Pi 5's clocks.
- The Pi 500's keyboard is the machine's USB keyboard on RP1's first DWC3
  host, as on the Pi 5. The real Pi 500's keyboard is a USB device too.

## Status of the proofs of RC17

STATUS_TABLE

## Left for later

- The RO7 checklist by a person (`apt update`, the pointer on a desktop).
- Ubuntu Server and the desktop image on the Pi 500 and the CM5 are not in
  a test.
- The SoC's DWC2, which Ubuntu's and the CM5 section's `dtoverlay=dwc2`
  turn on, is tier T3 (RC16).
