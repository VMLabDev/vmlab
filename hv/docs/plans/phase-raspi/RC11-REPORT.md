---
slug: phase-raspi-rc11
kind: verification
created: 2026-11-29
card: 1331
---

# RC11 of phase raspi: SDHOST and the DMA engine (B1)

The verification report of row RC11 of `DESIGN.md`. The codes are those of
the design. Every number is *measured* on helios (QEMU 11.1.3) on
2026-11-29 unless it says otherwise.

## What the card built

- **SDHOST** (`vmlab-hv-devices/src/sd/sdhost.rs`, RD3). The SD host
  controller of the BCM2835 family at `0x3f20_2000` on GPU interrupt 56,
  driving the SD card model of RC2 (RD5): the command register with its
  response flags, `NEW_FLAG` that clears at once (the card is never busy),
  `FAIL_FLAG` and a command time-out where the card gives no response, the
  four response words (an R2 with its CRC byte, as Linux's MMC core reads
  it), the status register whose busy, block and error bits clear when 1 is
  written, the host configuration with its interrupt enables, `SDEDM` with
  the FIFO thresholds, the fill of the FIFO and a state machine that is in
  `READDATA` or `WRITEDATA` while a transfer moves and in data mode after it,
  `FORCE_DATA_MODE`, the byte and block counts, and a FIFO of 16 words
  behind the data port. A read fills the FIFO from the card as it empties; a
  write passes each word to the card as it comes. The data flag is a level,
  and the interrupt line is high while the busy, block or SDIO bit is set or
  while the data flag is and its enable is. A snapshot of the controller
  with its card (RG7 at the device).
- **The DMA engine's transfers to and from a peripheral**
  (`bcm2835/dma.rs`). A port trait, `DreqPort`, that SDHOST implements, and
  `Dma::attach(dreq, bus address, port)`: a control block whose source or
  destination is SDHOST's data register (bus `0x7e20_2040`) moves through
  the port in bulk; paced by the DREQ of its `PERMAP` (13), it stops where
  the peripheral asks for nothing and the channel is held, active, with its
  progress in its source, destination and length registers, and goes on at
  the next `Dma::poll` (each millisecond of the machine) or the next start.
  `ABORT` of a held block goes on with `NEXTCONBK`, which Linux's
  `bcm2835-dma` clears first. The BCM2835 layout runs channels 0 to 14
  (group B1); the BCM2711 layout of RC1 and RC4 is unchanged (0 to 10, and
  the 40-bit channels kept as written). From the oracle: the address
  registers end where the transfer ended and the length reads 0, `PAUSED`
  is set when a chain ends, a reset keeps the registers of the last block,
  a start with no block leaves the channel active and idle, and `ENABLE`
  reads `0xffff` at reset.
- **The Pi 3B with its SD card** (`raspi.rs`). SDHOST in the map of B1
  with the machine's one disk (`bus = "sd"`) and the DMA engine with its 15
  channels, 11 to 14 on GPU interrupt 27 (`dma11` to `dma14` of
  `bcm2710-rpi-3-b.dtb`); SDHOST's data port attached on DREQ 13. A Pi 3B
  now takes its SD card; it still refuses `board_firmware` (its firmware
  stage is not here yet) and more than one disk.
- **RO2's harness**: `a64_boot_lockstep --raspi-sd <image>` gives QEMU's
  leader the image as its SD card (`snapshot=on`), and `--past-missing 1`
  goes past a read of a device that our machine lacks; `RaspiKernel` in
  `oracle/boot.rs` gains the field `sd`.

Shared interfaces that changed: `Dma::new` takes 11 or 15 lines (the number
of lines picks the layout), `Dma` gains `attach` and `poll`, the trait
`DreqPort` is new, and `RaspiKernel` has a field `sd`.

## Sources read

RS1 *from memory* (the DMA chapter of "BCM2835 ARM Peripherals": the
registers of a channel, the control block, DREQ pacing and `PERMAP`).
RS3, the tree `bcm2710-rpi-3-b.dtb` of the pinned image, as data (the
`mmc@7e202000` node: interrupt `<2 24>`, `dmas = <&dma 13>`,
`brcm,pio-limit = <1>`; the DMA node: its 16 interrupts and
`brcm,dma-channel-mask = <0x7f35>`). RS7, read and not copied: Linux's
`drivers/mmc/host/bcm2835.c` (the `sdhost-bcm2835` that the image's kernel
binds; the order in which it issues a command, starts the DMA, drains the
last three words of a read by PIO, polls `SDEDM` and waits for the busy
interrupt) and `drivers/dma/bcm2835-dma.c` (the control blocks of a slave
transfer and how a channel is stopped) of `raspberrypi/linux` `rpi-6.12.y`,
and QEMU's `hw/sd/bcm2835_sdhost.c` and `hw/dma/bcm2835_dma.c`, to settle
the FIFO and the interrupt. RS6, QEMU's `raspi3b` over qtest. No file under
`target/arm` was read (X1).

## The proofs of the row

### RO1 for SDHOST and the DMA engine

QEMU's `raspi3b` puts the card of `-drive if=sd` on SDHOST once GPIO 48 to
53 are set to ALT0, as Linux's pin control sets them for the `sdhost` node.
`just raspi3b-sdhost-oracle` (`scripts/raspi3b-sdhost-oracle.py`) sets the
pins outside the recording and records three runs into
`docs/hwref/raspi3b-sdhost-oracle.json`, intercepting the interrupt output
of SDHOST in the card runs and of each DMA channel in the DMA run:

- `sdsc` (64 MiB) and `sdhc` (4 GiB), 1,376 steps each: the reset values,
  Linux's reset of the controller, the identification with CMD5 failing,
  CID, CSD, a long response asked of a short command, select with busy,
  the SCR and the high-speed switch by PIO, a single block read and write
  by PIO with the data and block interrupts, a read of three blocks through
  channel 4 paced by DREQ 13 with the drain of its last three words and
  CMD12, a write of two blocks through `D_DREQ`, the written blocks read back
  by DMA, deselect and CMD0.
- `dma`, 331 steps: the reset values of the 15 channels, `ENABLE`, a copy
  that interrupts, `INT` and `END` cleared by writes, a chain of two blocks,
  a 2D copy, a fill from an ignored source on channel 12 and a copy on
  channel 14 (the lite channels on the shared line), resets, and an abort
  of an idle channel.

`sd/sdhost_oracle.rs` replays every step inside `just ci::check` on our
SDHOST, card and DMA engine, with RAM below: it compares every read (the
data port and RAM included: every byte of every transfer) and the level of
every intercepted output after every step. All three pass: 1,715 values
compared in each card run, 546 in the DMA run. The DMA run has **no
allowed difference**. The allowed differences of the card runs, each with
its reason in `ALLOWED`, `MASKED` and `ALLOWED_LINES`:

- `SDHCFG`, `SDCDIV` and `SDTOUT` read what was written; QEMU answers no
  read of them (0);
- the OCR window, the CID, the CSD and the high-speed switch status: the
  card's own, as in RC2;
- `SDEDM`'s state machine is in `READDATA` or `WRITEDATA` while a PIO
  transfer moves; QEMU's stays in data mode;
- `SDHSTS` bits 0 and 8: our data flag is a level (words in the FIFO, bytes
  still to write) and no SDIO interrupt is raised; QEMU latches the data
  flag at each word and sets the SDIO bit as its data interrupt, so its
  line stays high after a PIO transfer until the bit is cleared. The line
  is compared everywhere else, the busy and block interrupts included.

Unit tests of `sd/sdhost_tests.rs` (nine) cover what QEMU does not show:
a channel started before its command waits for the DREQ and finishes at the
next poll, an abort of a held channel as Linux stops it, a read of 1,024
blocks (Linux's largest request) in a chain of two control blocks, and a
snapshot in the middle of a PIO read restored on a new controller. The
machine test `sdhost_reads_the_card_of_the_pi_3b_through_a_dma_channel`
runs a small kernel of ours on the Pi 3B that brings the card up through
SDHOST's registers, reads two blocks through channel 4 paced by DREQ 13,
drains the last three words and stops with CMD12.

### RO2 to the mount of the root

`just raspi3b-sd-lockstep` (hv/) runs `a64_boot_lockstep` with
`--raspi-board pi3b --raspi-sd <image>`: QEMU's `raspi3b` held at EL1 with
no PMU leads, with the image's `kernel8.img` (6.18.50), the image's
`bcm2710-rpi-3-b.dtb` with one CPU node and the Bluetooth node disabled,
the image's root on its command line and the pinned image as its SD card
(`snapshot=on`); our Pi 3B with one vCPU and QEMU's dumped tree follows,
taking the leader's device reads and the RAM that its devices wrote, as
the runs of RC1 and RC10 do. Our machine has no disk in this run: what
SDHOST and the DMA engine of the leader answer is a device read, and the
blocks that its DMA engine writes into RAM are adopted.

Run 1 ended where RC10's design ends a run, at the first read of a device
that our Pi 3B lacks: the RNG at `0x3f10_4000` (tier T3 until a later
card), after 1,256,567,010 instructions with no CPU difference (2,227 s),
before the kernel probes SDHOST. So the harness gained `--past-missing
1`: a read of a device that our machine lacks takes the leader's answer,
as every device read does, each such page is named once, and the run ends
at `--until`. Run 2, with it and `--until "EXT4-fs (mmcblk0p2): mounted
filesystem"`:

- the two runs meet at the kernel's first instruction, `0x200000`, as in
  RC10 (X4 taken from the leader);
- it went past three devices that B1 does not have yet: the RNG
  (`0x3f10_4000`), the DWC2 (`0x3f98_0044`, RC12) and the thermal sensor
  (`0x3f21_2004`);
- it ended because our serial log held the text, after **1,722,613,760
  instructions with no CPU difference**, in 3,440 s (0.50 million a
  second); 730 interrupts, 41,285 device reads taken from the leader, 272
  loads (2,838 bytes) of RAM adopted in 8 pages;
- the log on both sides: `sdhost-bcm2835 3f202000.mmc: loaded - DMA
  enabled (>1)`, `mmc0: new high speed SDHC card at address bd71` (QEMU's
  card), `mmcblk0: p1 p2` and `EXT4-fs (mmcblk0p2): mounted filesystem
  ... ro` at 1.79 s.

The device findings of the run are the pages where our device would have
answered otherwise. SDHOST's (`0x3f20_2000`, 2,309 reads) and the DMA
engine's (`0x3f00_7000`, 158 reads) come from our machine having no card in
this run: its commands fail (`FAIL_FLAG` in `SDCMD`) and its channel 4
waits for a DREQ that never comes, which is our model doing what it should
without a card. The rest are the T3 pages above, the radio's SDHCI, the
mini UART and the two controllers, as in RC10.

### S1: Raspberry Pi OS Lite on the Pi 3B to the login

`just raspi3b-sd-s1` (hv/) takes the pinned Raspberry Pi OS Lite of RC2
(`2026-10-06-raspios-trixie-arm64-lite`), `kernel8.img` and
`bcm2710-rpi-3-b.dtb` from its boot partition, dumps the tree that QEMU's
`raspi3b` hands that kernel with the image's root on the command line and
the console on the PL011 (`console=ttyAMA1`: in the base tree of the Pi 3B
the PL011 is `serial1`), disables the Bluetooth node as RC2 did, builds
`vmlab-hv` in release and runs `s1_raspi.rs`
`raspberry_pi_os_lite_boots_from_sdhost_to_the_login_on_the_pi_3b`: the
Pi 3B with 4 vCPUs and 1 GiB boots with that kernel and tree (RF8) and the
card as a qcow2 overlay on the image, the test waits for `login:` on the
PL011 and stops the machine with `quit` on the control socket.

Result: 1 passed, the login **41.6 s** after the start (release build, on a
loaded helios). The log (kernel 6.18.50 of the image) has `Machine model:
Raspberry Pi 3 Model B`, `sdhost-bcm2835 3f202000.mmc: loaded - DMA enabled
(>1)` at 1.61 s, `mmc0: new high speed SDHC card at address b368`,
`mmcblk0: mmc0:b368 VMLAB 2.87 GiB`, `mmcblk0: p1 p2`, `EXT4-fs
(mmcblk0p2): mounted filesystem ... ro` at 1.83 s, `re-mounted ... r/w` at
13.3 s, and `raspberrypi login:`. No I/O error and no SDHOST time-out. The
overlay holds 699 MB that the first boot wrote. The four vCPUs ran 24.0
billion instructions to the login (4.37, 7.17, 5.78 and 6.62 billion).

The first run of S1 found a fault that RO1 could not: `SDHBLC` was masked
to the nine bits that the driver's comment names, and Linux asks for up to
1,024 blocks (`max_req_size` of 512 KiB), so each such read moved nothing
and timed out after 10 s (`timeout waiting for hardware interrupt`, then an
I/O error after three tries); that run reached the login in 598.8 s. The
counts now keep every bit, and the unit test of 1,024 blocks holds it.

The probe errors of the log are the devices that are not here yet or are
T3 by design, as in RC10: `dwc_otg` (-22, RC12), the radio's SDIO card on
`mmcnr` (`Failed to initialize a non-removable card`, at once), the mini
UART's 8250 port (-EINVAL), the thermal zone (-5), `bcm2835_vchiq`, the PMU
(RK2), `brcmvirt-gpio` and `bcm2708_fb`. The mailbox tags that the boot
sent and the property channel does not answer: `0x00030080`, `0x00038042`
(`SET_SDHOST_CLOCK`: without an answer the driver takes the rate of its
clock and sets the divider itself), `0x00040010` and `0x00048020`.

## Measurements

- **Speed (the bench pin of #1205).** The aarch64 boot row (`bench/run.py
  --backend vmlab-hv --arch aarch64 --vcpus 1 --suite boot --guest
  debian-13 --repeats 3 --cpus 14-15,30-31`, release builds, the AAVMF
  pair of `VMLAB_HV_FIRMWARE_DIR_AARCH64`), before on `7cceced6` (`next` at
  the start of the card) and after on `d92550ca` (this card's code). The
  four rows are in `hv/bench/history/aarch64.jsonl`.

  | Workload | Before | After |
  |---|---|---|
  | `boot_to_agent_ready` (s, median of 3) | 40.21 (38.63, 40.21, 45.99) | 36.35 (36.35, 60.64, 32.24) |
  | `boot_mips` (median of 3) | 449.80 | 499.08 |

  Host load: the load average was 8.4 at the start of the before row and
  14.9 at the start of the after row (32 CPUs); the lockstep of RO2 ran on
  one other core during both. The second after repeat (60.64 s) ran while
  other cards' builds loaded the host. Two earlier attempts were void and
  are not in the rows: in the first the debian-13 template's `disk.qcow2`
  was rewritten (at 21:39) under the overlay of the running before row,
  and in the second an after repeat hung before agent ready at the same
  place (the guest's AppArmor profiles at about 200 s of guest time) while
  `just ci::check` ran beside it; the before binary of `next` had hung the
  same way. The rows do not move beyond the noise, and the `virt` path has
  no change of this card: the DMA engine and SDHOST are devices of the
  raspi machines only.

## Status of the proofs of RC11

| Proof | Status |
|---|---|
| RO1 for SDHOST and the DMA engine | Holds: three replays in `just ci::check`; the DMA run with no allowed difference, the card runs with the differences above. |
| RO2 to the mount of the root | Holds: from the kernel entry to the mount of the root, 1,722,613,760 instructions with no CPU difference (`just raspi3b-sd-lockstep`, outside `just ci::check`), past the three T3 devices of B1 with `--past-missing 1`. |
| S1, Raspberry Pi OS Lite to the serial login on the Pi 3B | Holds (`just raspi3b-sd-s1`, outside `just ci::check`: its inputs are fetched): the login in 41.6 s. |
| Speed before and after (#1205) | The aarch64 boot row does not move: 40.21 s before, 36.35 s after. |

## Left for later cards

The firmware stage of the Pi 3B (a Pi 3B refuses `board_firmware`), the
answer to `SET_SDHOST_CLOCK`, machine snapshots of the Pi 3B with its card
(RG7, RC13), and the `LITE` bit of `DEBUG` on channels 7 to 14 (QEMU
reports none; it only shortens the frames that Linux builds).
