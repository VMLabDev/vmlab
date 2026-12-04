---
slug: phase-raspi-rc9
kind: verification
created: 2026-11-30
card: 1386
---

# RC9 of phase raspi: acceptance of group B2

The verification report of row RC9 of `DESIGN.md`: RO3 and RO4 for the
three images on the three boards of group B2, and RO7. The codes are those
of the design. Every number is *measured* on helios on 2026-11-30 unless it
says otherwise.

## What the card built

- **RO4 in `just ci::hv-gate`.** `vmlab-hv-tests/tests/s1_raspi_acceptance.rs`
  has one test per image and board, nine in all. Each test boots the
  unmodified image through the firmware stage to the login on the serial
  console and then to agent ready. The agent arrives through the first-boot
  files of RV2, written as `src/template/sdcard.rs` writes them: the agent
  and the bootstrap's `install.sh` under `vmlab/` on the FAT boot partition,
  and one `runcmd` entry, with the image's default user where the image
  names none, appended to the image's own cloud-init `user-data`. The SD card
  is a qcow2 overlay 1 GiB larger than the image. The test writes the
  first-boot files with mtools into a copy of the boot partition and puts
  the changed 64 KiB blocks into the overlay, so the image is never written.
  The machine is the one that vmlab's `describe::raspi` composes: the board,
  4 vCPUs, the board's RAM, the SD card with the machine state of a
  snapshot, the GENET on a stream socket, the framebuffer, and the agent on
  `com2`, the mini UART.
  `ci::hv-gate` now fetches the three images
  (`hv/scripts/raspi-images.sh` into `.ci-cache/raspi-images`, unpacked
  sparse, with the download removed after the unpack), builds the
  `linux-aarch64` agent and a release `vmlab-hv`, and sets the five
  variables of the test. `just raspi-ro4` in `hv/` runs the same tests by
  hand and keeps each run's `dmesg`, serial log and vmlab-hv log.
  `docs/agents/hv-gate.md` names the new inputs. The nightly workflow gets
  the `aarch64-unknown-linux-musl` target, mtools and tesseract.
- **The desktop image is pinned**:
  `2026-10-06-raspios-trixie-arm64.img.xz`, sha256
  `976766570bee2aaf3047dd78649cfe82abb8fe9687b7f15030cd533ba4e9f7a9`, the
  same release as the pinned Lite image.
- **Three things that the boots missed**, each found by the tests and fixed:
  1. **`vcgencmd` had no answer.** The images' `vcgencmd` has no VCHIQ here
     and reaches the firmware through `/dev/vcio` with the mailbox tag
     `0x30080`. The machine left the tag unprocessed, so
     `vcgencmd get_throttled` printed its own command back. The property
     channel now answers it (`Property::gencmd`): `get_throttled` is
     `throttled=0x0` (the never-throttled state of tag `0x30046`),
     `measure_temp` is `temp=45.0'C` (tag `0x30006`), `get_mem arm` and
     `get_mem gpu` give the memory split, and any other command gets the
     firmware's `error=1 error_msg="Command not registered"`.
  2. **The mini UART lost bytes on the way out.** It wrote each byte to its
     nonblocking socket with `write_all` and dropped the byte on
     `WouldBlock`. When the host's reader fell behind, an agent frame lost
     a byte, the host's decoder skipped to the next frame, and an exec
     waited for an exit that it never saw. One run of about 20 before the
     fix hung in an agent exec in a way that fits this (Raspberry Pi OS Lite
     on the CM4, the exec after a `dmesg` of some 40 KiB); the cause was
     read from the code, not caught in the act. No exec hung in the 21
     test runs after the fix. The mini UART now has an 8-byte transmit
     FIFO that drains as the socket takes bytes: `LSR` bits 5 and 6 and the
     extra status register show it fill, and the transmit interrupt comes
     when it is empty. A snapshot keeps what waits in it (a section without
     it, written before this card, restores with it empty).
  3. **`bcm2835-power` did not bind.** It checks the bridge ID of the
     power manager's ASB (`0xfe00a020`, the first read that RC1's lockstep
     stopped at) and of the BCM2711's `rpivid_asb` (`0xfec11020`), read 0,
     logged `ASB register ID returned 0x00000000` and gave up. The real
     Pi 4B logs `Broadcom BCM2835 power domains driver`. Both blocks are now
     register files of tier T2 (`Kind::Asb`, `Kind::RpividAsb`): the ID
     reads `BRDG` (`0x62726467`), and each control register acknowledges a
     stop request at once.
- **A fix on `next`.** The merge of AC4 (#1202) and C7 left
  `the_window_device_takes_any_display_and_is_in_the_snapshot_digest`
  (`vmlab-hv-vmm/src/builder.rs`) without the `sbi` field of
  `Boot::Firmware`, so the vmm's tests did not compile. The test now names
  `sbi: None`.

## Sources read

RS3: the boot partitions and `cmdline.txt` of the three images, read as
data with mtools. RS6: the kernel's own reads, as RC1's lockstep and this
card's logs show them (the ASB at `0xfe00a020` and `0xfec11020`). The
bridge ID value, the ASB's stop and acknowledge bits and the format of
tag `0x30080` are *from memory*: the first of the BCM2835 power domain
driver, the second of the public `raspberrypi/utils` documentation of
`vcgencmd`. The reference log of a real Pi 4B Rev 1.4 (operator PQ5, the
factory's files, not copied into the repo). No QEMU source, no file under
`target/arm` (X1), and no Linux source was read.

## The proofs of the row

### RO4: the three images on the three boards

`just raspi-ro4 /home/vmlab/src/stc/b1386/images reaches_agent_ready`
(release build, three tests at a time, the same test binary and inputs
that `ci::hv-gate` uses), commit `2c48a83e`: 9 passed, 0 failed, in 745.7 s.

Times from the start of vmlab-hv, three machines at a time on helios
beside other cards' builds:

| Image | Board | Serial login (s) | Agent ready (s) | Reboot back at the agent (s) | Power-off ended (s) | `snapshot_save` / `snapshot_load` (s) |
|---|---|---|---|---|---|---|
| Lite | Pi 4B | 83.1 | 89.8 | 171.8 | 175.4 | 0.6 / 4.1 |
| Lite | Pi 400 | 82.6 | 89.3 | 175.9 | 179.6 | 1.3 / 2.8 |
| Lite | CM4 | 85.8 | 92.4 | 177.2 | 180.8 | 0.7 / 4.3 |
| Desktop | Pi 4B | 116.2 | 122.8 | 264.6 | 269.8 | 0.7 / 4.4 |
| Desktop | Pi 400 | 113.7 | 120.4 | 265.6 | 271.4 | 1.1 / 6.6 |
| Desktop | CM4 | 113.2 | 120.1 | 272.5 | 276.4 | 0.9 / 3.4 |
| Ubuntu Server | Pi 4B | 83.2 | 107.0 | 271.3 | 291.9 | 0.5 / 11.3 |
| Ubuntu Server | Pi 400 | 80.2 | 103.9 | 265.4 | 288.3 | 1.1 / 13.3 |
| Ubuntu Server | CM4 | 82.2 | 105.5 | 248.1 | 277.0 | 0.5 / 2.6 |

Each board loads its own tree and its kernel names its own model; the agent
reports the commit it was built from. Before the three fixes above the
same tests ran six times in full or in part on earlier commits of the card
(`c7f5f6d8` to `e9b51e10`); their failures were the test's own
assumptions (a `quiet` command line, cloud-init writing over tty1, the
arguments of `login`) and the three findings.

### RO7 per board

The test runs every step that a machine can show by itself. What it
checks, for each image on each board:

| Item | What the test checks | Lite | Desktop | Ubuntu Server |
|---|---|---|---|---|
| 1. The kernel log from its first line | `dmesg` starts with `Booting Linux` and names the board; the serial console shows it from there unless the command line says `quiet` | Holds on all three | Holds in `dmesg` on all three; the desktop's `cmdline.txt` says `quiet splash`, so the serial console has only the warnings, as on a real board | Holds on all three |
| 2. The root mounts from the SD card and first boot grows it | `/` is `/dev/mmcblk0p2`, and its size after the first boot is above the image's | 2.53 GB to 3.75 GB on all three | 6.20 GB to 8.04 GB on all three | 4.38 GB to 5.90 GB on all three |
| 3. A login on the serial console and on the framebuffer | The serial login; Enter on the USB keyboard, then `tesseract` reads `login` off the framebuffer | Holds on all three | Serial: holds. Framebuffer: the desktop does not start on the firmware framebuffer, which shows the text console (below) | Holds on the 4B and the 400; on the CM4 the serial login only (no USB host, below) |
| 4. An address from the lab's DHCP, `apt update` | The GENET gets the peer's lease (`10.42.0.50/24` on `eth0`) | Lease on all three | Lease on all three | Lease on all three |
| 5. Keys at the framebuffer console, the pointer on the desktop | A name typed on the USB keyboard reaches the getty of tty1, which asks for the password (read off the framebuffer) | Holds on all three, the CM4 through the SoC's xHCI | Not checked: no desktop | Holds on the 4B and the 400; not on the CM4 |
| 6. `vcgencmd get_throttled` and `/proc/cpuinfo` | `throttled=0x0`; `Model` and `Revision` of the board (`b03115`, `c03130`, `b03140`) | Holds on all three | Holds on all three | Holds on all three (Ubuntu ships `vcgencmd` too) |
| 7. `reboot` back to the login, `poweroff` ends the machine | A reboot through the agent runs the firmware stage again and comes back to the login and the agent; a power-off through the agent ends vmlab-hv with exit 0 | Holds on all three | Holds on all three | Holds on all three, with one hang below |
| 8. A snapshot during a file copy | A 256 MiB copy runs while `snapshot_save` runs; the copy ends with the right SHA-256; `snapshot_load`; the copy ends again with the right SHA-256 | Holds on all three | Holds on all three | Holds on all three |
| 9. The agent answers, `vmlab exec` runs | The agent's handshake and every exec above, over the same wire as `vmlab exec` (RC8's e2e run is `vmlab exec` itself on the Pi 4B) | Holds on all three | Holds on all three | Holds on all three |
| 10. Four cores online | `nproc` is 4 | Holds on all three | Holds on all three | Holds on all three |

Card #1563 adds the APT part of item 4 to `vm.raspi`. The e2e scenario
waits for the agent on Raspberry Pi OS Lite on the Pi 4B, then requires
`apt update` to exit zero through the lab's NAT. It uses the image's
configured repositories, omits optional translation indexes to fit the
Lite image's disk, and fails on any fetch error.

What RO7 asks of a person and the RC9 test does not do:

- **The desktop** (items 3 and 5) does not come up. The framebuffer of
  every desktop run shows the text console of tty1 (grey, green and blue
  on black). The Raspberry Pi OS kernel has no `simpledrm` (RU1,
  `RC4-REPORT.md`), and the firmware stage never applies
  `vc4-kms-v3d` (RQ3), so the compositor has no KMS device. The desktop
  on `bcm2708_fb` needs an X11 session on `fbdev` or the KMS phase, as
  RC4 said. The pointer on the desktop is therefore not checked.
- **Ubuntu on the CM4 has no USB host** (items 3 and 5 at the framebuffer).
  Its `config.txt` asks the CM4 for the DWC2 in host mode
  (`dtoverlay=dwc2,dr_mode=host`), which the firmware stage applies (RC18),
  but group B2 does not model the DWC2 (RD2, tier T3): the kernel logs
  `dwc2 fe980000.usb: Bad value for GSNPSID: 0x00000000`. Raspberry Pi OS
  on the CM4 uses the SoC's xHCI (`otg_mode=1`) and has keys. Card #1562
  gave group B2 its DWC2 (the last section).
- **A power-off that did not end, once.** In one of five runs of Ubuntu on
  the CM4 (commit `e9b51e10`), the agent acknowledged the power-off and the
  machine was still running 8 minutes later, with nothing more on the
  serial console. The four other runs ended 15 to 19 s after the request.
  Card #1561 found where it stops and fixed it (the section on it below).

### RO3 without the QEMU side, and against the real Pi 4B

The test reads the kernel's whole log through the agent. On every image
and board it requires the line of each T1 device that binds
(`PROBED`: the firmware, `bcm2835-power`, `bcm2835-wdt`, the RNG200, the
PL011, the mini UART, the EMMC2, the GENET, `bcm2708_fb`), and refuses a
line of a T1 device with "error", "fail", "timeout", "timed out" or
"not found", except the allowed `supply vpcie... not found, using dummy
regulator` of the PCIe host, which the real board logs too.

The QEMU side of RO3 is not run for the images: QEMU's `raspi4b` has no
firmware stage, so it cannot boot an unmodified image; RC1 and RC2 compared
the kernel's log with QEMU's to the root mount. The reference here is the
log of the real Pi 4B Rev 1.4 (PQ5; its kernel is 6.18.33-haos-raspi, not
the images' kernels). The driver lines of the T1 devices, ours (Raspberry
Pi OS Lite on the Pi 4B) against the real board's:

| Device | Ours | The real board | Reason |
|---|---|---|---|
| PL011 | `ttyAMA0 at MMIO 0xfe201000 ... PL011 rev3`, the console | `ttyAMA1`, the radio's UART | RF6: no radio, the PL011 is the console. |
| Mini UART | `ttyS0 at MMIO 0xfe215040 ... 16550` | not bound | RF6: the agent's port; the real board's tree keeps it off. |
| EMMC2 | `mmc0: SDHCI controller on fe340000.mmc ... using ADMA`, `VMLAB 4.00 GiB` | no SD card (the box boots from USB) | The SD card of RD5. |
| PCIe host | `IB MEM 0x0000000000..0x00bfffffff -> 0x0000000000` | `IB MEM 0x0000000000..0x01ffffffff -> 0x0400000000` | RC5: the base tree's `dma-ranges`; the firmware writes another for 8 GiB. |
| VL805 | `hcc params 0x00080001` | `hcc params 0x002841eb` | RC5: the xHCI of vmlab-hv; the quirks are the real board's. |
| GENET | `GENET 5.0 EPHY: 0x0000` | the same | |
| RNG200, watchdog | `hwrng registered`, `Broadcom BCM2835 watchdog timer` | the same | |
| Power domains | `Broadcom BCM2835 power domains driver` (after this card) | the same | Was `ASB register ID returned 0x00000000`, fixed above. |
| Firmware | `Attached to firmware from 2026-11-25...`, hash of zeros | a real date and hash | No Broadcom firmware runs. |
| Framebuffer | `bcm2708_fb soc:fb: FB found 1 display(s)` | none (KMS) | RQ3. |
| VCHIQ | `failed to set channelbase`, `Could not initialize vchiq platform` | not in its log | Tier T3, as designed (RD1). |
| HEVC decoder | `rpi-hevc-dec feb00000.codec: Failed to probe hardware - -19` | not in its log | Tier T3 (RQ1). |

## Measurements

- **Speed (the bench pin of #1205).** The aarch64 boot row (`bench/run.py --backend vmlab-hv
  --arch aarch64 --vcpus 1 --suite boot --guest debian-13 --repeats 3
  --cpus 14-15,30-31`, the AAVMF pair of `/usr/share/AAVMF`, release
  builds). Before: `next` at `ccdc62d3` (the newest `next` when the bench
  ran, a few merges past this card's base `7369b2a2`). After: this card at
  `2c48a83e`. Three rounds on helios beside other cards' builds and this
  card's own `ci::check`:

  | Round | Side | `boot_to_agent_ready` (s), the three repeats | Median | `boot_mips` median | Load average at the start |
  |---|---|---|---|---|---|
  | 1 | before | (first not printed), 31.12, 41.09 | 33.47 | 536.06 | 4.2 |
  | 1 | after | (first not printed), 82.20, 104.76 | 82.20 | 223.75 | 6.0, rising to 20.7 |
  | 2 | after | 56.79, 64.24, 34.78 | 56.79 | 372.58 | 17.5, falling to 8.9 |
  | 2 | before | 53.06, 33.30, 36.33 | 36.33 | 496.98 | 8.5 |
  | 3 | after | stopped: the guest went to systemd's emergency shell when `/boot/efi`'s device timed out under the load | | | 10.8 |

  The row does not measure this card: the debian-13 guest boots on
  `virt`, and the card changes only the `raspi` machine's mailbox, mini
  UART and register files and a test of the vmm; no code that a `virt`
  boot runs. The fastest repeats of the two sides are 31.1 s and 34.8 s.
  The medians follow the load of the host, which rose during each "after"
  side; the rows are not added to `hv/bench/history/aarch64.jsonl`, whose
  rows name the commit of the checkout that ran the bench (`next` for both
  sides here), not the binary.
- **The boots on the emulator**, the medians of the run above: to the serial login 83 s (Lite), 114 s (desktop) and 82 s (Ubuntu); to agent ready 90 s, 120 s and 105 s. RC7's Lite boot to the login took 42.6 s to 50.6 s with one machine at a time and no first boot; here the first boot resizes the root and runs cloud-init, three machines run at once, and the image boots with the GENET on a peer.

## Shared interfaces changed

- `vmlab-hv-devices`: `Aux::transmit` (the machine calls it at each poll),
  `regfile::Kind::Asb` and `Kind::RpividAsb`. The aux block's snapshot
  section gains `tx` (absent: empty).
- `ci::hv-gate` needs `curl`, `xz`, mtools, the `aarch64-unknown-linux-musl`
  target and, to read the framebuffer, `tesseract`, and downloads about
  3.2 GiB once.

## Status of the proofs of RC9

| Proof | Status |
|---|---|
| RO4: the three images on the three boards, to the login and to agent ready | Holds: 9 of 9 on `2c48a83e`, `just raspi-ro4`. |
| RO4 in `ci::hv-gate` | The recipe runs the nine tests with their inputs. The full gate was not run by this card (the lead runs it, `hv/AGENTS.md`); `just raspi-ro4` runs the same tests with the same inputs. |
| RO3 | Holds without the QEMU side on all nine; against the real Pi 4B, the differences above. |
| RO7 per board | The table above: items 1, 2, 6, 7, 8, 9, 10 hold on every image and board; item 4 holds without `apt update`; items 3 and 5 hold on Lite everywhere and on Ubuntu on the 4B and the 400, and not on the desktop or on Ubuntu on the CM4. |
| `just ci::check` | See the card's result. |

## The power-off of Ubuntu on the CM4 that did not end (card #1561)

Measured on helios on 2026-12-03, release `vmlab-hv` and the
`linux-aarch64` agent of the card's branch.

- **Reproduced.** The RO4 test of Ubuntu Server on the CM4
  (`ubuntu_server_reaches_agent_ready_on_the_cm4`), four at a time, four
  rounds: 15 of 16 power-offs ended, 17 to 33 s after the request. One
  (round 3) did not end: the guest went on running, at a few million
  instructions a second per vCPU, until the run's limit killed it 17
  minutes later.
- **Where it stopped: in the guest, before the kernel's power-off.** The
  serial log (systemd logging to the kernel's log, below) and the guest's
  journal, read from the SD card's overlay with `debugfs`, show it.
  logind took the power-off at 133.3 s. Ubuntu's
  `unattended-upgrade-shutdown` (the main process of
  `unattended-upgrades.service`, which has `TimeoutStopSec=1800`) had been
  started at 117.9 s and was still starting. It reached
  `GLib.unix_signal_add` at 135.3 s, systemd sent it SIGTERM about 0.3 s
  later, and it never handled it: it logged nothing more, and of the units
  that began to stop it alone never stopped. systemd waits 30 minutes for
  it. The vmlab-hv log has no access to the power manager's watchdog after
  the request, so the kernel never reached its power-off. The PSCI path
  (the CM4 has none), the mailbox's power tags and the watchdog were not
  involved, and no device blocked the kernel's shutdown.
- **What does not reproduce it.** A power-off from a snapshot of the guest
  at agent ready after the reboot, each in a new vmlab-hv: 30 of 30 ended.
  The same after a restart of `unattended-upgrades.service` and a wait of
  0 to 17 s in steps of 1 s (44 power-offs), and of 0 to 4.9 s in steps of
  0.1 s (10): all ended. 150 restarts each followed by a plain stop after a
  random wait of 0 to 6 s: every stop ended. The hang needs the slow boot,
  where the helper takes 17 s to start, and the power-off within it. On
  the emulator that window is wide; on a real board it is narrow.
- **The fix is in the agent** (`guest/agent/src/unix/linux.rs`). Before it
  asks systemd for a power-off, a reboot or a halt, the agent starts a
  shutdown guard as a transient unit with no default dependencies, which
  the shutdown therefore does not stop. From 60 s after the request it
  looks at systemd's jobs every 15 s, and kills with SIGKILL the unit of a
  stop job that is running in two looks in a row. The rest of the shutdown
  then goes on as systemd plans it, with its unmounts. A unit that never
  stops is killed at most 90 s after the request, within the 120 s that
  the host's agent rung gives a guest with no ACPI power button (the
  `raspios` and `ubuntu-raspi` profiles) before it cuts the power. A guard
  that cannot start does not stop the shutdown.
- **Its tests.** The agent's unit test
  `the_shutdown_guard_kills_only_a_stop_job_that_stays_running` runs the
  guard against a `systemctl` that plays back systemd's jobs: only the stop
  jobs that run in two looks in a row are killed, and the guard ends when
  systemd stops answering. RO7 7 of the three Ubuntu tests now starts a
  unit that ignores SIGTERM with `TimeoutStopSec=1800`, which is the
  failing path every time, before the power-off, and requires the
  power-off to end. Before it asks for the power-off the test sets
  systemd's log target to the kernel's log, not to `/dev/console`: Ubuntu's
  last `console=` is `tty1`, so systemd's shutdown showed only on the
  framebuffer.

## Raspberry Pi Desktop on the firmware framebuffer (card #1572)

On helios the pinned Raspberry Pi OS desktop image from RC13b booted on
the Pi 3B. Xorg's fbdev driver opened `/dev/fb0` (BCM2708 FB) at
1024×768 and ran the image's Raspberry Pi Desktop on X session. The
test starts that session with `xinit` because the firmware framebuffer
alone does not make the seat graphical to logind.

`vmlab vm screenshot` captured the desktop and a blue target with the
pointer over it after `vmlab vm mouse-move`. A `vmlab vm click` then turned
the target green in the next capture. The desktop-image case of
`s1_raspi_b1_acceptance` checks the same framebuffer and USB tablet path
in `just ci::hv-gate`, including the visible cursor movement and the color
change on a click. The KMS work remains in RQ3.

## Card #1562: the DWC2 of group B2, and Ubuntu on the CM4 with USB

Measured on helios on 2026-12-03.

- **What the trees say.** Ubuntu Server's `current/bcm2711-rpi-cm4-io.dtb`
  (read with `dtc` on helios) has the DWC2 as `usb@7e980000`:
  `brcm,bcm2835-usb`, one register range `<0x7e980000 0x10000>`, SPI 73
  level high (`<0x00 0x49 0x04>`), `dr_mode = "host"`, disabled until
  `overlays/dwc2.dtbo` sets `status = "okay"`. That tree has no
  `xhci@7e9c0000`. Ubuntu's `config.txt` has `dtoverlay=dwc2` under `[all]`
  (OTG mode, so on the 4B and the 400 too) and `dtoverlay=dwc2,dr_mode=host`
  under `[cm4]`. Raspberry Pi OS has no `dtoverlay=dwc2` for B2 and
  `otg_mode=1` under `[cm4]`.
- **The machine** (`vmlab-hv-vmm/src/raspi.rs`, `map::DWC2`). Every board
  of B2 has the DWC2 model of RC12 at `0xfe98_0000` on SPI 73, with no MPHI.
  Its DMA goes through the `/soc` alias, as the DMA engine's
  (`map::BUS_RAM_MASK`). On the 4B and the 400 its root port, the USB-C
  port, is empty. On the CM4 its root port has the IO board's USB2514 hub
  with a keyboard on port 1 and a tablet on port 2. The CM4 has one USB 2.0
  port, which `otg_mode` gives to the DWC2 or to the SoC's xHCI: the display's
  keys and pointer go to the DWC2 when the tree that the firmware stage
  loads turns the DWC2 on and leaves the xHCI off
  (`cm4_port_on_dwc2`), else to the xHCI as before. A reset runs the stage
  again and moves the port with the new tree. The DWC2 is reset with the
  machine and kept by a snapshot (section `dwc2`). An online snapshot of a
  B2 machine saved by an older vmlab-hv has no such section, so loading it
  fails with `snapshot lacks section "dwc2"`, as for the ASB register files
  that RC9 added to B2. Offline snapshots are not affected.
- **Unit tests** (`raspi/tests.rs`).
  `the_dwc2_of_the_pi_4b_answers_and_raises_spi_73` reads `GSNPSID` and the
  empty powered port, then raises and lowers SPI 73.
  `the_cm4s_usb_port_is_on_the_host_that_its_tree_turns_on` boots a CM4
  through the stage: `dtoverlay=dwc2,dr_mode=host` puts the port on the DWC2
  and its root port shows the hub, then `otg_mode=1` moves it to the xHCI
  across a reset, and so does a `config.txt` with neither line.
- **RO4 in `ci::hv-gate`** (`s1_raspi_acceptance.rs`, the same nine tests).
  The exception for Ubuntu on the CM4 is gone: it types at tty1 like the
  others. Where the image turns the DWC2 on (Ubuntu, `dwc2_on`), RO3 requires
  the `dwc2` driver on `fe980000.usb` and its `DWC OTG Controller` line.
  `fe980000.usb` is a T1 device, and `bad value` is a probe error (the
  `GSNPSID` line). The two dummy-regulator lines are allowed, as on B3. On
  Ubuntu on the CM4 the test also requires the keyboard bound on the DWC2's
  bus.
- **The runs** on `511c8cbb`, with the images of `hv/scripts/raspi-images.sh`
  and two machines at a time beside other cards' builds:

  | Image | Board | Serial login (s) | Agent ready (s) | Reboot back at the agent (s) | Power-off ended (s) | Result |
  |---|---|---|---|---|---|---|
  | Ubuntu Server | CM4 | 123.2 | 145.7 | 337.5 | 376.8 | pass |
  | Ubuntu Server | Pi 4B | 123.7 | 148.0 | 333.1 | 370.7 | pass |
  | Lite | CM4 | 181.8 | 205.5 | 357.4 | 364.8 | pass (the port on the xHCI: the keyboard on `fe9c0000.xhci`, no DWC2 line) |
  | Ubuntu Server | Pi 400 | 229.4 | 272.1 | 533.7 | did not end | the power-off hang below |
  | Ubuntu Server | Pi 400, run again alone | 92.7 | 139.0 | 284.9 | 305.7 | pass |

  Ubuntu on the CM4, from its `dmesg`: `dwc2 fe980000.usb: DWC OTG
  Controller`, `new USB bus registered, assigned bus number 1`, then
  `QEMU QEMU USB Keyboard as /devices/platform/soc/fe980000.usb/usb1/1-1/1-1.1/...`
  and the tablet on `1-1.2`. A name typed on the keyboard reached the getty
  of tty1, which asked for the password (read off the framebuffer). On the
  4B in OTG mode the driver says `Configuration mismatch. dr_mode forced to
  host` and registers bus 3 with nothing on it. On both, `dwc2_check_params`
  warns of `max_packet_count=511` and `max_transfer_size=65535`, as on B1
  (RC13b) and B3 (RC17b).
- **The power-off of Ubuntu on the Pi 400 that did not end.** Every step
  passed to the reboot. After the power-off request the serial console
  printed nothing more, and the vCPUs went on running for 15 minutes until
  the run was stopped. Run again alone, the same test passed. This is the
  hang of RO7 7 above, seen on the CM4 before the DWC2 existed, now on the
  400. It stays left for later.
