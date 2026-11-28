---
slug: phase-raspi-rc2
kind: verification
created: 2026-11-28
card: 1254
---

# RC2 of phase raspi: the SD card and the SDHCI of the BCM2711

The verification report of row RC2 of `DESIGN.md`. The codes are those of
the design. Every number is *measured* on helios (QEMU 11.1.3) on
2026-11-28 and 29 unless it says otherwise.

## What the card built

- **RD5, the SD card** (`vmlab-hv-devices/src/sd/card.rs`). An SD memory
  card in SD mode on a `DiskImage`: the states of the identification and
  the transfer modes, CID, CSD of version 1 (SDSC, byte addresses, up to
  2 GiB) and of version 2 (SDHC and SDXC, block addresses, above 2 GiB),
  SCR, card status with the spec's two kinds of error report, single and
  multiple block read and write, erase (the blocks read zeros after it),
  `CMD6` with high speed, `ACMD6`, `ACMD13`, `ACMD22`, `ACMD41` without
  S18A, no `CMD11`, no `CMD23` (the SCR says so), no write-protect groups,
  no lock. The size of the image is rounded up to what the CSD can say;
  the rounding reads zeros and a write to it is refused as out of range,
  so the image never grows. A qcow2 overlay works as for any disk.
- **The EMMC2** (`sd/sdhci.rs`, RD2). An SDHCI of the specification 3.00
  with one slot, at `0xfe34_0000` on SPI 126: every register of the
  standard set at any access width (the 32-bit shadow writes of
  `sdhci-iproc` too), PIO, SDMA with its boundary, and ADMA2 with 32-bit
  descriptors, auto `CMD12`, the busy end of an R1b command, the status
  enables and the signal enables, the three software resets, and a
  snapshot of the controller with its card. DMA addresses are bus
  addresses through the window of `emmc2bus` (`dma-ranges`: the first GiB
  of RAM at bus `0xc000_0000`). The capabilities are QEMU's
  (`0x0521_34b4`) with SDMA and ADMA2 added. Linux binds
  `brcm,bcm2711-emmc2` and says `mmc0: SDHCI controller on fe340000.mmc
  [fe340000.mmc] using ADMA`.
- **`DiskBus::Sd`** in `vmlab-hv-proto` (a shared type: one variant). The
  Pi 4B takes one disk, `bus = "sd"`, with an image and no CD-ROM, PCI
  address, port, channel, unit or `vmstate`; `q35`, `pc` and `virt`
  refuse an SD disk. The disk is in the machine's disk registry, so it is
  flushed when the machine ends.
- **The radio's SDHCI** at `0xfe30_0000` is the same controller without a
  card, in place of the register file of tier T2 (RU4 below). The two
  controllers drive SPI 126 together through a shared line
  (`raspi.rs`, `SharedLine`).

## Sources read

RS4: the SD Physical Layer Simplified Specification 3.01 and the SD Host
Controller Simplified Specification 3.00, from memory, as each file header
says. RS3: the device tree `bcm2711-rpi-4-b.dtb` of the image (the EMMC2
node, its interrupt, `broken-cd`, the supplies, the `dma-ranges` of
`emmc2bus`, the radio's `mmcnr` on the same interrupt). RS6: QEMU's
`raspi4b` over qtest (`scripts/raspi-sd-oracle.py`). No QEMU source and
no Linux source was read for this card. No file under `target/arm` was
read (X1).

## The proofs of the row

### RO1 for the SDHCI and the card

QEMU's `raspi4b` builds two `generic-sdhci` with the same capabilities.
`-drive if=sd` puts the card on the one at `0xfe30_0000`; its EMMC2 at
`0xfe34_0000` has no card (its present state reads `0x01fa_0000`, which
ours reads too without a card). So `just raspi-oracle`
(`scripts/raspi-sd-oracle.py`) records the controller at `0xfe30_0000`, the
model that our EMMC2 is compared with, into
`docs/hwref/raspi4b-sd-oracle.json`: three runs, 4,608 steps. `registers`
reads every register at reset, at byte and half-word widths, writes the
plain ones, the clock and a reset of all. `sdsc` (a 64 MiB image) and
`sdhc` (4 GiB) go through the identification, `CMD8` with a voltage the
card lacks, `ACMD41` as inquiry and with HCS, an illegal `CMD55` in ready,
CID, CSD, `CMD13` to another card, select, an illegal command reported by
the next response, `CMD16`, the SCR, `ACMD6`, `CMD6` query and switch,
single and multiple block reads and writes with auto `CMD12` by PIO and
the blocks read back, a misaligned address (SDSC), a busy command while a
transfer holds the data lines, deselect, an open-ended read stopped by an
abort, and `CMD0`. The image's first MiB holds `(7 i + 3) & 0xff`. QEMU's
relative card address is random; the replay puts ours in its place.

`sd/oracle.rs` replays every step inside `just ci::check`: all three runs
pass, comparing 1,487 and 1,494 reads in the two card runs (more than
80 in the register run), the buffer data port included. The allowed differences, each with its
reason in `ALLOWED`:

- the capabilities: SDMA and ADMA2 added (QEMU's `raspi4b` has neither,
  so its controller does no DMA, and RO1 covers PIO only; SDMA and ADMA2
  are proved by the unit tests of `sd/tests.rs` and by the S1 boot);
- the CID and the CSD: ours name vmlab's card and say what it does (no
  partial or misaligned blocks, no write-protect groups, no lock);
- the OCR window: the spec's bits 15 to 23, QEMU sets 8 to 23;
- `CMD8` with VHS 2: no response, as the spec says; QEMU echoes it;
- the `CMD6` status: for a group asked for function 15 the card names its
  current function, as the spec says; QEMU answers 15;
- a misaligned address on the SDSC card: refused with `ADDRESS_ERROR`, as
  a card whose CSD says no `READ_BLK_MISALIGN` must; QEMU reads it;
- after an abort and the data line reset the transfer is over; QEMU's
  present state keeps DAT inhibit and the buffer read enable.

Two findings of the oracle that the model follows: QEMU drops a command
that needs the data lines (data, or a busy response) while a transfer
holds them, and it sets the DAT line active bit for a write and for a
read until its last block. A valid command clears the reported errors
even when its response carries no status (`CMD2`'s R2): the spec's clear
condition B, which QEMU shows.

### The snapshot with the card in use

Snapshots of a raspi machine are refused until RC7 (RG7), so the test is
at the device: `sd/tests.rs`
`a_snapshot_in_the_middle_of_a_pio_read_continues_on_a_new_controller`
saves the controller and its card after a block and a half of a four-block
read, restores the state into a new controller on the same image, reads
on, and gets the 2,048 bytes of the image with transfer complete and the
interrupt line as it was. `a_snapshot_while_sdma_waits_at_its_boundary`
saves and restores while an SDMA write waits at its boundary and finishes
it. A state for a machine without a card, and a broken state, are refused.

### S1: Raspberry Pi OS Lite from its SD card to the login

`just raspi-sd-s1` (hv/) fetches Raspberry Pi OS Lite 64-bit
`2026-10-06-raspios-trixie-arm64-lite.img.xz` (sha256 `483db18a…ff422843`,
3,078,619,136 bytes unpacked: an SDHC card of exactly that size), takes
`kernel8.img`, `bcm2711-rpi-4-b.dtb` and `cmdline.txt` from its boot
partition, dumps the tree that QEMU's `raspi4b` hands that kernel
(`scripts/raspi-sd-inputs.sh`), builds `vmlab-hv` in release and runs
`vmlab-hv-tests/tests/s1_raspi.rs`
`raspberry_pi_os_lite_boots_from_its_sd_card_to_the_login`: the Pi 4B with
4 vCPUs and 2 GiB boots with that kernel and tree (RF8) and the card as a
qcow2 overlay on the image, the test waits for `login:` on the PL011 and
stops the machine with `quit` on the control socket.

Result: 1 passed, the login 47.1 s after the start (release build, on a
loaded helios). The log (kernel 6.12 of the image) has
`mmc0: SDHCI controller on fe340000.mmc [fe340000.mmc] using ADMA` at
1.54 s, `mmc0: new high speed SDHC card at address b368`, `mmcblk0:
mmc0:b368 VMLAB 2.87 GiB`, `mmcblk0: p1 p2`, `EXT4-fs (mmcblk0p2):
mounted filesystem ... ro` at 1.75 s, `re-mounted ... r/w` at 13.1 s,
systemd's `multi-user.target`, and `raspberrypi login:`. No I/O error and
no `mmc0` timeout. The overlay holds 699 MB that the first boot wrote (its
swap file among them). The four vCPUs ran at least 21.0 billion
instructions to the login (the JIT's counts at its last report of each,
4.0, 5.0, 5.0 and 7.0 billion).

What the boot needs beside the image, each from outside the image:

- The command line is the image's root (`root=PARTUUID=27b94958-02`,
  `rootfstype=ext4 fsck.repair=yes rootwait`) without its `resize`, with
  the console on the PL011 (`console=ttyAMA1`: in the base tree the PL011
  is `serial1`) and `earlycon`, `ignore_loglevel` for RU4, and
  `systemd.mask=userconfig.service`: the image's first-boot wizard for a
  user waits on the console with no time limit, where Raspberry Pi
  Imager's `userconf.txt` would answer it (RV2, RC8).
- The tree disables `/soc/serial@7e201000/bluetooth`: the Bluetooth child
  of the PL011 takes the port as a serdev, so the console has no tty and
  no getty, and its driver waited on two command timeouts of 2 s
  (`Bluetooth: hci0: command 0xfc18 tx timeout` at 24.9 and 26.9 s). RF6
  (RC3) makes this edit in the firmware stage.

A debug build of `vmlab-hv` boots the kernel and mounts the root too, but
systemd then loads its units for more than the minute of the hardware
watchdog that it arms (`bcm2835_wdt`, which the kernel feeds for 44 s
after the last ping from userspace), so the board resets and boots again
(measured: the kernel's pings every 8 s stop 44 s after systemd opened
the watchdog, and the reset comes 16 s later). The recipe builds a
release binary for that reason.

## RU4: does a driver of a T3 or disabled device delay the boot?

Yes, the radio's SDHCI did. As a register file of tier T2 that never
raises its interrupt, every command of Linux's `mmc-bcm2835` (bound to
`mmcnr`, `non-removable`, with the `wifi@1` child) waited 10 s:
`mmc1: Timeout waiting for hardware interrupt` every 10 s from 19.6 s of
the boot on, eight times in the first 92 s, while systemd started. The
controller of this card without a card answers each command with a
command timeout at once: `mmc1: Failed to initialize a non-removable card`
at 9.95 s, and no wait. RF6 (RC3) also disables the `wifi` node.

The Bluetooth child of the PL011 delayed it too: two command timeouts of
2 s, and no tty for the console's getty (S1 above). `bcm2835_vchiq` fails
at `VCHIQ_INIT` at once (as in RC1) and waits for nothing. `bcm2708_fb`
fails with -2 until RC4. No other driver of a T3 device or a disabled node
waited in the log of the S1 boot.

## Measurements

- **Speed (the bench pin of #1205).** The aarch64 boot row (`bench/run.py
  --backend vmlab-hv --arch aarch64 --vcpus 1 --suite boot --guest
  debian-13 --repeats 3 --cpus 14-15,30-31`, release build, governor
  `performance`), before on `ca55cc54` (`next`) and after on `a653b11e`
  (this card's code), one after the other on helios with the same AAVMF
  pair (`VMLAB_HV_FIRMWARE_DIR_AARCH64`). The four rows are in
  `hv/bench/history/aarch64.jsonl`.

  | Workload | Before | After |
  |---|---|---|
  | `boot_to_agent_ready` (s, median of 3) | 34.86 (36.25, 34.13, 34.86) | 33.51 (33.51, 33.19, 34.62) |
  | `boot_mips` (median of 3) | 514.00 | 532.34 |

  Host load: the load average was 13.8 at the start of the before row and
  10.4 at the start of the after row (32 CPUs); outside the pin 4.6 to 7.5
  busy CPUs of 28 per repeat, inside it 0.84 to 0.88 (the VM). The rows
  do not move beyond that noise, and the `virt` path has no change of this
  card: one match arm in `virt.rs` and one in `builder.rs` refuse an SD
  disk. Another card's bench and VM ran on helios at the same time.
- **The Pi 4B to the login.** 47.1 s from the start of `vmlab-hv`, at
  least 21.0 billion instructions on four vCPUs (S1 above). RU3's count
  to agent ready waits for RC3 and RC8.

## Status of the proofs of RC2

| Proof | Status |
|---|---|
| RO1 for the SDHCI and the card | Holds: three replays in `just ci::check`, the allowed differences with reasons. |
| S1, Raspberry Pi OS Lite to the serial login with RF8 | Holds (`just raspi-sd-s1`, outside `just ci::check`: its inputs are fetched): the login in 47.1 s. |
| A snapshot test with the card in use | Holds at the device (machine snapshots are RC7). |
| RU4 | Answered above. |
| Speed before and after (#1205) | The aarch64 boot row does not move: 34.86 s before, 33.51 s after. |

## Left for later cards

RC3 sets the EMMC2's DMA window from the tree it writes (with the
firmware's `dma-ranges` for more than 1 GiB the bus addresses equal the
physical ones, and the window here would alias RAM from 3 GiB on a 4 or
8 GiB board). RC7 snapshots the machine with its card. RC11 drives the
same card from SDHOST.
