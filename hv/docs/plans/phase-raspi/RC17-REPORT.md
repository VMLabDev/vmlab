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
- **The GEM's queue pointers keep their upper half** (a fix of RC16's GEM,
  found by this card's RO4 on the 8 GiB Pi 500). `macb` writes `TBQPH`,
  `TBQP`, `RBQPH` and `RBQP` before it sets `DMACFG.ADDR64`. A write of
  `DMACFG` now puts the upper halves on the current descriptors (below,
  run 1).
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
  and refusing a frame while quiesced; the PHY at address 0; a ring above
  4 GiB whose bases are written before `ADDR64` (`nic/gem/tests.rs`);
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

Run on helios at commit `b3a92af1` (the code of the last code commit),
`cargo test -p vmlab-hv-tests --test s1_raspi_b3_acceptance -- --test-threads
3` with the variables of `just raspi-b3-ro4`, while `just ci::check` of the
same commit ran: **6 passed, 0 failed, in 545.0 s** (the five boots and the
allow-list's unit test).

| Image on board | RAM | Serial login (s) | Agent ready (s) | NIC, lease | Save / load during the copy (s) | Reboot back to the agent (s) | Power-off, exit 0 (s) |
|---|---|---|---|---|---|---|---|
| Raspberry Pi OS Lite on `pi5` | 4 GiB | 67.7 | 71.0 | `macb`, 10.42.0.50 | 7.8 / 38.1 | 195.1 | 198.3 |
| Raspberry Pi OS Lite on `pi500` | 8 GiB | 97.7 | 101.5 | `macb`, 10.42.0.50 | 60.8 / 52.1 | 289.6 | 292.9 |
| Raspberry Pi OS Lite on `cm5` | 2 GiB | 69.6 | 73.0 | `macb`, 10.42.0.50 | 12.2 / 30.0 | 201.9 | 205.0 |
| Raspberry Pi OS with desktop on `pi5` | 4 GiB | 114.2 | 117.5 | `macb`, 10.42.0.50 | 11.6 / 29.5 | 303.2 | 321.9 |
| Ubuntu Server 26.04.1 on `pi5` | 4 GiB | 91.7 | 118.7 | `macb`, 10.42.0.50 | 51.1 / 14.8 | 305.1 | 328.6 |

The times are from the start of `vmlab-hv`, on a shared host. On every
run `/proc/cpuinfo` gave the board's model and revision (`c04170`,
`d04190`, `b04180`), `vcgencmd get_throttled` answered `throttled=0x0`, the
keyboard enumerated on RP1's first DWC3 host under `dwc3`, and the first
boot grew the root (Lite from 2,533,359,616 to 3,749,707,776 bytes, the
desktop from 6,199,181,312 to 8,044,675,072, Ubuntu from 4,380,194,816 to
5,904,514,560). On the desktop image the framebuffer shows the text
console (`Debian GNU/Linux 13 raspberrypi tty1`, read by `tesseract`): its
desktop does not start on the firmware framebuffer, as on B2 (RC9, RU1).

Three runs before this one failed, each on a fault that the run found
and this card fixed:

- **Run 1** (`6221f724`): the desktop's `exec` of `dmesg` never ended,
  and the Pi 500's `eth0` timed out on every transmit. Two faults, the
  first two below.
- **Runs 2 and 3** (`5ad43864`, `09f7250e`): with a 16-byte held FIFO the
  desktop passed, but the Pi 500's `dmesg` came back cut to 24,576 bytes
  (and a Pi 5 given 8 GiB for the comparison did the same). Its transmits
  still timed out.

The three faults:

1. RP1's `uart0` dropped what the host socket did not take (above).
2. The 16-byte FIFO overflowed: Linux writes 16 bytes at a transmit
   interrupt into what the tree calls a 32-byte FIFO.
3. **The GEM's queue pointers lost their upper half.** With 8 GiB Linux puts
   the GEM's rings above 4 GiB (the transmit ring at DMA address
   `0x11_077c_8000`). `macb` writes `TBQPH` and `TBQP` before it sets
   `DMACFG.ADDR64`, and the model computed its current descriptor when
   `TBQP` was written, so it walked zero descriptors at `0x77c8000` and
   never sent the driver's frames. A debug build that logged each
   transmit showed it. A write of `DMACFG` now puts the upper halves
   (`TBQPH`, `RBQPH`) on both queue pointers. RC16's boards had at most
   4 GiB, where Linux's rings are below 4 GiB and the upper half is 0.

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

- **Speed (the bench pin of #1205).** The aarch64 boot row: `bench/run.py
  --backend vmlab-hv --arch aarch64 --vcpus 1 --suite boot --guest
  debian-13 --repeats 3 --cpus 14-15,30-31`, release builds, the AAVMF
  pair of `/usr/share/AAVMF`. Before is `next` at the start (`ae47e70a`),
  after is this card's code (`b3a92af1`), both given with `--hv-bin`
  (`b1425/bench.sh` on helios, run from a copy of `hv/bench`, so the rows
  are not in `hv/bench/history`). The run shared the host with this card's
  `just ci::check` (load average 14 to 36 on 32 CPUs).

  | Round | Before `boot_to_agent_ready` (s) | After | Before `boot_mips` (median) | After |
  |---|---|---|---|---|
  | 1 (before first) | 106.58 (106.58, 44.42, 120.57) | 41.97 (58.87, 33.89, 41.97) | 187.03 | 430.29 |
  | 2 (after first) | 92.74 (one repeat) | 50.28 (34.09, 50.28, 82.12) | 229.32 | 358.78 |

  The second round's "before" stopped after one repeat: the check's tests
  held the host's VM slots (`need 1 VM slots`). The spread of each side is
  larger than any difference between them, so the run shows no slowdown
  and measures none either. On `virt` the card changes one guard in the
  PL011's `DR` write (`hold` is false there) and nothing else that runs:
  the GEM, RP1, the MIPs, the DWC3 and the register files' names are
  Raspberry Pi devices.
- **The boots of RO4** are in the table above: 68 to 98 s to the login
  and 71 to 119 s to agent ready, three machines at a time beside the
  check. RC16 measured 59 s to the login with RV2's files on a Pi 5.

## Differences from the board

- The CM5 runs the tree of the CM5 with eMMC on an SD card: the eMMC modes
  of its tree are not used.
- Every board of B3 reports the Pi 5's clocks.
- The Pi 500's keyboard is the machine's USB keyboard on RP1's first DWC3
  host, as on the Pi 5. The real Pi 500's keyboard is a USB device too.

## Status of the proofs of RC17

| Proof | Status |
|---|---|
| The board tables of the Pi 500 and the CM5 | Built, with unit tests of the stage and the VMM in `just ci::check`. |
| RG7 for B3 | Holds: S1 snapshot tests on the three boards (online, offline, the debug port) in `just ci::check`; a snapshot during a copy on each board and image in `ci::hv-gate`. |
| The framebuffer on B3 | Holds: `bcm2708_fb` finds one display, and the login and the typed name are read off it on every image but the desktop's, whose tty1 is the display manager's. |
| The vmlab side for B3 | Built: the three boards validate, resolve and describe with snapshots, the GEM and com2, in `just ci::check`. |
| RO4 per board | Holds in `ci::hv-gate`: Raspberry Pi OS Lite on the Pi 5, the Pi 500 and the CM5, and the desktop image and Ubuntu Server on the Pi 5, to agent ready (6 passed). |
| RO3 per board | Holds without the QEMU side (QEMU has no B3): every T1 device binds and none logs an error, two lines allowed with their reasons. |
| RO5 | RC14's CPU proof, our side of RO3, and RO4. No board log was available (Q5). |
| RO7 per board | The items a machine can check are automated in `ci::hv-gate` and hold on the three boards; the person's run (`apt update`, the pointer) comes before B3 is called done. |
| Speed before and after (#1205) | Measured on a loaded host: no slowdown seen, the spread larger than any difference. |

## Left for later

- The RO7 checklist by a person (`apt update`, the pointer on a desktop).
- Ubuntu Server and the desktop image on the Pi 500 and the CM5 are not in
  a test.
- The SoC's DWC2, which Ubuntu's and the CM5 section's `dtoverlay=dwc2`
  turn on, is tier T3 (RC16).
