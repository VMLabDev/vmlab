---
slug: phase-raspi-rc13b
kind: verification
created: 2026-11-30
card: 1394
---

# RC13b of phase raspi: USB under the upstream `dwc2` driver, and RO4 of Ubuntu and the desktop image on B1

The verification report of card RC13b (#1394), split out of RC13 (#1387).
The codes are those of `DESIGN.md`. Every number is *measured* on helios
on 2026-11-30.

## The premise of the card, checked

RC13 wrote that Ubuntu Server for Pi reaches the login on the Pi 3B with
no USB, because its `dtoverlay=dwc2` gives the controller to the upstream
`dwc2` driver, which "does not bring our DWC2 model up". That is not so.
The DWC2 model of RC12, unchanged, works under the upstream driver.

Ubuntu Server 26.04.1 on `pi3b`, at `next` (`9bb9565e`), with
`ignore_loglevel dwc2.dyndbg=+p` added to `cmdline.txt` of a copy of the
image, gives the driver's whole log on the serial console:

- `Configuration mismatch. dr_mode forced to host`: the overlay asks for
  `dr_mode = "otg"`, and `GHWCFG2`'s operating mode is 6 (a host-only
  core), so the driver forces host mode and never reads the ID pin.
- `Core Release: 2.94a`, `Forcing mode to host` (GUSBCFG's ForceHstMode,
  then GINTSTS.CurMod), `Internal DMA Mode`, `Host Mode`.
- The FIFO sizes it writes and reads back: `grxfsiz` 0x400 to 0x306,
  `gnptxfsiz` 0x04000000 to 0x04000306, `hptxfsiz` 0x01f40000 to
  0x01f40706.
- The port: power, the connection, two resets (`hprt0=00001101`), then
  `usb 1-1: new high-speed USB device number 2 using dwc2`, the LAN9514's
  hub with 5 ports, `smsc95xx ... eth0`, the keyboard and the tablet, all
  within 13 s of the kernel's start.

Without `ignore_loglevel` none of these lines reaches the serial console:
the `dwc2` module loads from the initial RAM disk after the console's log
level has dropped. A serial log with no USB line is what RC13 read; the
kernel's buffer (`dmesg`) has them all.

The one line that differs from a real board is
`dwc2_check_params: Invalid parameter max_packet_count=511` (and
`max_transfer_size=65535`). The driver's defaults for the BCM2835 are
larger than the counters the model's `GHWCFG3` gives (a 15-bit transfer
size and an 8-bit packet count, the values the QEMU oracle of RC12
recorded), so it caps them to 32767 and 255 and goes on. It is a warning,
not an error, and the model runs a transfer of those sizes whole. The
identity registers stay those of the oracle: a change there would move
`dwc_otg` too, and nothing needs it.

So the card's model change is none. What it adds is the proof.

## What the card adds

- **A unit test of the upstream driver's host init** (`usb/dwc2/tests.rs`,
  `the_upstream_dwc2_driver_brings_the_host_up`): the steps of the driver's
  log above, in its order, that `dwc_otg` does not take: the host-only
  operating mode and the `GHWCFG3` caps it reads, the core reset, the
  forced host mode with CurMod reading host at once, the FIFO flushes, the
  `HCFG` clock select, the three FIFO sizes read back as written, the port
  power and reset with the value the driver logs (`0x1101`), the hub
  enumerated, and a control IN at the capped packet count (255 packets of
  64 bytes) that ends after the hub's 18 bytes with 254 packets left.
- **RO4 of Raspberry Pi OS with desktop and Ubuntu Server on the Pi 3B**
  (`vmlab-hv-tests/tests/s1_raspi_b1_acceptance.rs`). The B1 acceptance
  test of RC13 takes the image as a parameter (`Image`: Lite, desktop,
  Ubuntu) and has two new tests,
  `raspberry_pi_os_desktop_reaches_agent_ready_on_the_pi_3b` and
  `ubuntu_server_reaches_agent_ready_on_the_pi_3b`, beside the six Lite
  tests. What changed for every image:
  - RO7 1 accepts a serial console without the kernel log when the
    command line says `quiet` (the desktop's does, as on a real board),
    as the B2 test of RC9 does;
  - RO7 5 requires the keyboard's line in `dmesg` on every image
    (`USB HID v1.11 Keyboard [QEMU QEMU USB Keyboard] on
    usb-3f980000.usb-1.2`, now in `PROBED`) and prints which driver runs
    the DWC2; on the desktop, whose tty1 is the display manager's, no key
    is typed and the framebuffer is read instead;
  - RO3 checks the lines of the `dwc2` driver as a T1 device, with the two
    dummy-regulator lines (`supply vusb_d not found`, `supply vusb_a not
    found`) in the allow-list: the board's tree gives the controller no
    regulators, and a real Pi 3B under `dwc2` logs the same.
  `just ci::hv-gate` already sets the three image variables, so it runs the
  new tests with no change; `just raspi-b1-ro4` in `hv/` now sets them too.
- **The desktop image's pin.** The card says RC13 found it pinned nowhere.
  It is pinned on `next` by URL and sha256 in `hv/scripts/raspi-images.sh`
  (`2026-10-06-raspios-trixie-arm64.img.xz`, `976766...e4f7a9`), by RC9's
  commit `81f37bf6`, which merged after RC13 looked. This card adds no pin.

## RO4 on the Pi 3B (outside `just ci::check`, in `ci::hv-gate`)

The run of the whole file, commit `5ff87d24` (the code of the last
commit; the commits after it are this report), a release `vmlab-hv`, two
tests at a time (`cargo test --release -p vmlab-hv-tests --test
s1_raspi_b1_acceptance reaches -- --test-threads 2`, the variables of
`just raspi-b1-ro4`): **8 passed, 0 failed, in 885.7 s**.

| Image on board | Serial login (s) | Agent ready (s) | DWC2 driver | NIC driver, lease | Keyboard | Save / load during the copy (s) | Reboot back to the agent (s) | Power-off, exit 0 (s) |
|---|---|---|---|---|---|---|---|---|
| Ubuntu Server 26.04.1 on `pi3b` | 64.2 | 77.5 | `dwc2` | `smsc95xx`, 10.42.0.50 | enumerated (`hid-generic` at 11.1 s), typed at tty1 | 0.8 / 2.2 | 191.6 | 213.3 |
| Raspberry Pi OS with desktop on `pi3b` | 112.1 | 115.5 | `dwc_otg` | `smsc95xx`, 10.42.0.50 | enumerated (`hid-generic` at 3.3 s); tty1 is the display manager's | 0.7 / 2.0 | 255.0 | 267.7 |
| Raspberry Pi OS Lite on `pi3b` | 77.1 | 80.5 | `dwc_otg` | `smsc95xx`, 10.42.0.50 | enumerated, typed at tty1 | 15.0 / 21.2 | 190.2 | 220.4 |
| Lite on `pi3bplus` | 72.1 | 75.5 | `dwc_otg` | `lan78xx`, 10.42.0.50 | enumerated, typed | 11.0 / 6.8 | 152.4 | 155.3 |
| Lite on `pi3aplus` | 78.7 | 82.0 | `dwc_otg` | `smsc95xx` (Q4), 10.42.0.50 | enumerated, typed | 11.6 / 29.6 | 203.1 | 221.0 |
| Lite on `cm3` | 64.6 | 68.0 | `dwc_otg` | `smsc95xx` (Q4), 10.42.0.50 | enumerated, typed | 0.6 / 1.7 | 122.7 | 125.3 |
| Lite on `cm3plus` | 66.1 | 69.5 | `dwc_otg` | `smsc95xx` (Q4), 10.42.0.50 | enumerated, typed | 0.7 / 1.7 | 144.8 | 162.9 |
| Lite on `zero2w` | 73.6 | 77.0 | `dwc_otg` | `smsc95xx` (Q4), 10.42.0.50 | enumerated, typed | 3.6 / 3.0 | 157.8 | 160.8 |

The times are from the start of `vmlab-hv`, on a shared host. The six
Lite rows show that the test's new checks (the keyboard's line, `dwc2` as
a T1 device) hold where `dwc_otg` runs. RO3 found no probe error on any
of the eight. On Ubuntu and on the desktop `vcgencmd get_throttled`
answered `throttled=0x0`. The desktop's root grew from 6,199,181,312 to
8,044,675,072 bytes, Ubuntu's from 4,380,194,816 to 5,904,514,560.

An earlier run, commit `209f272b` (the same test before its rustfmt
commits), filter `_pi_3b`: 4 passed in 545.1 s, Ubuntu at the login in
68.2 s and the agent in 80.6 s, the desktop in 113.1 s and 116.5 s.

## Measurements

- **Speed (the bench pin of #1205).** Not measured. The card changes no
  code that a machine runs: its commits are tests and this report. The
  model, the firmware stage and the emulator are those of `next`.
- **The boots of RO4**: in the tables above.

## Status of the proofs of RC13b

| Proof | Status |
|---|---|
| USB under the upstream `dwc2` driver, `dwc_otg` kept | Holds with no model change: Ubuntu's `dwc2` enumerates the hub, the network function, the keyboard and the tablet; Lite and the desktop keep `dwc_otg`. Unit test of the difference in `just ci::check`. |
| The desktop image pinned by URL and sha256 | Holds, by RC9's `81f37bf6` on `next`. |
| RO4 of Ubuntu Server on `pi3b`: serial login, agent ready, a lease, the keyboard in the guest's log | Holds, in `ci::hv-gate`. |
| RO4 of Raspberry Pi OS with desktop on `pi3b`: the same | Holds, in `ci::hv-gate`. |

## Left for later

The identity registers of the DWC2 are QEMU's (2.94a, a host-only core,
the narrow `GHWCFG3`), not a real BCM2837's; only the `dwc2_check_params`
warning shows it. Ubuntu and the desktop on the other five boards of B1
are not in a test. The RO7 checklist by a person (the pointer on the
desktop, `apt update`) stays as RC13 left it.
