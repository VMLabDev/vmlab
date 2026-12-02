---
slug: phase-raspi-rc17b
kind: verification
created: 2026-12-02
card: 1527
---

# RC17b of phase raspi: the DWC2 of the BCM2712, and Ubuntu and the desktop image on the Pi 500 and the CM5 (B3)

The verification report of card #1527, from the "left for later" lists of
RC16 and RC17. The codes are those of `DESIGN.md`. Every number is
*measured* on helios on 2026-12-02 unless it says otherwise.

## What the card built

- **The SoC's DWC2 on group B3** (`vmlab-hv-vmm/src/raspi.rs`, `b3::DWC2`).
  The trees of the three boards (`bcm2712-rpi-5-b.dtb`, `-500.dtb`,
  `-cm5-cm5io.dtb` of Raspberry Pi OS 2026-10-06, read with `dtc` on
  helios) have it as `usb@480000`: `brcm,bcm2835-usb`, `reg = <0x10
  0x480000 0x00 0x10000>`, SPI 73 level high, `status = "disabled"`, the
  power domain 6 of the firmware's `raspberrypi,bcm2835-power`, no
  regulators. Its parent's `dma-ranges` map the bus one to one onto the
  ARM's addresses. `dtoverlay=dwc2` turns it on: Ubuntu's `config.txt` has
  it under `[all]` (with `dr_mode = "otg"`), Raspberry Pi OS under `[cm5]`
  (`dr_mode=host`).
  - The machine now has the DWC2 model of RC12 at `0x10_0048_0000` on
    SPI 73, with nothing on its root port: the port is the board's USB-C
    port, which powers the board and has no device. Its DMA takes the 32
    bits of `HCDMA` as the address in RAM (`b3::DWC2_BUS_MASK`): the driver's
    32-bit DMA mask keeps its buffers below 4 GiB.
  - B3 has no MPHI: the line of the Pi 3B's MPHI is now optional in the
    interrupt wiring (`Interrupts::usb`).
  - The DWC2 is reset with the machine, served by the millisecond poll and
    kept by a snapshot (section `dwc2`, after RP1's peripherals). No release
    has B3 snapshots yet (`v0.49.0-alpha` is from 2026-11-26, RC17 from
    2026-11-30), so the new section breaks no saved snapshot.
  - The keyboard and the tablet of B3 stay on RP1's first DWC3 host: the
    display's input does not go to this DWC2 (`VmShared::dwc2` stays the Pi
    3B's).
  - `models_on` counts the DWC2 for the boot lockstep of B3.
- **A unit test** (`raspi/tests.rs`,
  `the_dwc2_of_the_pi_5_answers_and_raises_spi_73`): a program of ours on a
  Pi 5 reads the identity (`GSNPSID` 0x4f54294a), the powered and empty
  root port (`HPRT0` 0x1000), and sees interrupt ID 105 pending in the
  GIC's distributor only while the connection change is unmasked and the
  global interrupt is on.
- **RO4 of Ubuntu Server and Raspberry Pi OS with desktop on the Pi 500 and
  the CM5** (`vmlab-hv-tests/tests/s1_raspi_b3_acceptance.rs`), four new
  tests beside the five of RC17. RO3 of every test now also checks the
  DWC2 where the image's `config.txt` turns it on (`dwc2_on`: Ubuntu on
  every board, Raspberry Pi OS on the CM5): its platform device is bound to
  `dwc2` and the kernel log has `dwc2 1000480000.usb: DWC OTG Controller`.
  `1000480000.usb` is a T1 device of the probe check, `bad value` (the
  `Bad value for GSNPSID` of a DWC2 that does not answer) is a word of
  `PROBE_ERRORS`, and the two dummy-regulator lines are in the allow-list:
  the tree gives the DWC2 no `vusb_d` or `vusb_a` supply, so a real board
  logs them too. The images are those of RC9, pinned by URL and sha256 in
  `hv/scripts/raspi-images.sh`; `just ci::hv-gate` runs the new tests with no
  change, and `just raspi-b3-ro4` in `hv/` runs the file alone.

## RO4 on group B3 (outside `just ci::check`, in `ci::hv-gate`)

Commit `348bb450`, a release `vmlab-hv`, the variables of `just
raspi-b3-ro4` with the cached images, two tests at a time (`cargo test -p
vmlab-hv-tests --test s1_raspi_b3_acceptance -- --nocapture
--test-threads 2`): **10 passed, 0 failed, in 1114.1 s** (the nine boots and
the allow-list's unit test).

| Image on board | RAM | Serial login (s) | Agent ready (s) | SoC's DWC2 | Save / load during the copy (s) | Reboot back to the agent (s) | Power-off, exit 0 (s) |
|---|---|---|---|---|---|---|---|
| Ubuntu Server 26.04.1 on `pi500` (new) | 8 GiB | 72.7 | 88.8 | `dwc2`, bus 1 | 2.2 / 5.8 | 218.8 | 244.0 |
| Ubuntu Server 26.04.1 on `cm5` (new) | 2 GiB | 77.2 | 93.8 | `dwc2`, bus 1 | 0.6 / 2.6 | 210.1 | 227.5 |
| Raspberry Pi OS with desktop on `pi500` (new) | 8 GiB | 118.7 | 122.4 | off | 2.7 / 8.1 | 274.1 | 281.6 |
| Raspberry Pi OS with desktop on `cm5` (new) | 2 GiB | 122.2 | 125.5 | `dwc2`, bus 1 | 0.9 / 2.9 | 276.0 | 290.0 |
| Ubuntu Server 26.04.1 on `pi5` | 4 GiB | 82.7 | 98.9 | `dwc2`, bus 1 | 1.2 / 2.8 | 212.4 | 229.4 |
| Raspberry Pi OS with desktop on `pi5` | 4 GiB | 121.7 | 125.0 | off | 1.5 / 4.3 | 275.9 | 280.2 |
| Raspberry Pi OS Lite on `pi5` | 4 GiB | 86.2 | 89.6 | off | 1.0 / 2.8 | 155.0 | 157.7 |
| Raspberry Pi OS Lite on `pi500` | 8 GiB | 76.6 | 80.0 | off | 2.4 / 4.5 | 156.9 | 159.8 |
| Raspberry Pi OS Lite on `cm5` | 2 GiB | 97.2 | 106.4 | `dwc2`, bus 1 | 0.6 / 1.9 | 184.5 | 188.8 |

The times are from the start of `vmlab-hv`, on a shared host. On every
run `/proc/cpuinfo` gave the board's model and revision (`c04170`,
`d04190`, `b04180`), `vcgencmd get_throttled` answered `throttled=0x0`
where the image has it, `eth0` was on `macb` with the lease 10.42.0.50,
the keyboard enumerated on RP1's first DWC3 host under `dwc3`, the name
typed on it reached the getty of tty1 (not on the desktop, whose tty1 is
the display manager's), the first boot grew the root (Lite from
2,533,359,616 to 3,749,707,776 bytes, the desktop from 6,199,181,312 to
8,044,675,072, Ubuntu from 4,380,194,816 to 5,904,514,560), and RO3 found
no probe error of a T1 device.

The driver's lines where the DWC2 is on, Ubuntu on the Pi 500 for one (the
same on the Pi 5 and the CM5, and under Raspberry Pi OS on the CM5 without
the mismatch line, its overlay asking for host mode):

```
dwc2 1000480000.usb: supply vusb_d not found, using dummy regulator
dwc2 1000480000.usb: supply vusb_a not found, using dummy regulator
dwc2 1000480000.usb: Configuration mismatch. dr_mode forced to host
dwc2 1000480000.usb: dwc2_check_params: Invalid parameter max_packet_count=511
dwc2 1000480000.usb: dwc2_check_params: Invalid parameter max_transfer_size=65535
dwc2 1000480000.usb: DWC OTG Controller
dwc2 1000480000.usb: new USB bus registered, assigned bus number 1
dwc2 1000480000.usb: irq 30, io mem 0x1000480000
```

The mismatch line is the one RC13b explained on B1: the overlay asks for
OTG, the model's `GHWCFG2` says a host-only core, so the driver forces host
mode. The `dwc2_check_params` lines are RC13b's too: the model's
`GHWCFG3` is that of QEMU's oracle, narrower than the driver's defaults,
which it caps. Neither is an error.

## Measurements

- **Speed (the bench pin of #1205).** The aarch64 boot row: `bench/run.py
  --backend vmlab-hv --arch aarch64 --vcpus 1 --suite boot --guest
  debian-13 --repeats 3 --cpus 14-15,30-31`, release builds, the AAVMF pair
  of `/usr/share/AAVMF` (`VMLAB_HV_FIRMWARE_DIR_AARCH64`). Before is `next`
  at the start (`ab99e40e`), after is this card's code (`348bb450`), both
  given with `--hv-bin` (`b1527/bench.sh` on helios, run from a copy of
  `hv/bench`, so the rows are not in `hv/bench/history`). Other users' VMs
  and an e2e run shared the host (load average 12 to 19 on 32 CPUs).

  | Round | Before `boot_to_agent_ready` (s), median (repeats) | After | Before `boot_mips` (median) | After |
  |---|---|---|---|---|
  | 1 | 37.76 (37.76, 40.99, 37.70) | 38.30 (36.28, 38.30, 42.87) | 473.59 | 470.92 |
  | 2 | 53.18 (60.37, 53.18, 44.20) | 68.37 (68.37, 117.94, 61.34) | 336.19 | 267.99 |

  Round 1, the quieter one, shows no difference. In round 2 the load rose
  between the two sides and one repeat of the after side took 117.9 s: the
  spread of each side (16.2 s, 56.6 s) is larger than the difference
  between them. On `virt` the card changes nothing that runs: the DWC2 is
  built for the Raspberry Pi boards only.
- **The boots of RO4** are in the table above: 73 to 122 s to the login
  and 80 to 126 s to agent ready, two machines at a time.

## Differences from the board

- The USB-C port of the DWC2 has no device. On a board it is the power
  input, and a device on it needs device mode, which the model does not
  have (RD3).
- The identity registers are those of RC12's model (2.94a, a host-only
  core), not a BCM2712's; the `dwc2_check_params` lines show it.

## Status of the proofs

| Proof | Status |
|---|---|
| The DWC2 of the BCM2712 probes without errors | Holds: `dwc2` binds it and registers its bus on every image and board whose `config.txt` turns it on (Ubuntu on the three boards, Raspberry Pi OS on the CM5), no `Bad value for GSNPSID`. Unit test in `just ci::check`, RO3 in `ci::hv-gate`. |
| RO4 of Ubuntu Server on `pi500` and `cm5` | Holds, in `ci::hv-gate`. |
| RO4 of Raspberry Pi OS with desktop on `pi500` and `cm5` | Holds, in `ci::hv-gate`. |
| Speed before and after (#1205) | Measured on a loaded host: no slowdown in the quieter round, the spread of the other larger than any difference. |

## Left for later

- The RO7 checklist by a person (`apt update`, the pointer on a desktop),
  as RC17 left it.
