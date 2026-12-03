---
slug: phase-raspi-rc15
kind: verification
created: 2026-11-30
card: 1398
---

# RC15 of phase raspi: the PCIe host, the MIP and the RP1 function (B3)

The verification report of row RC15 of `DESIGN.md`. The codes are those of
the design. Every number is *measured* on helios on 2026-11-30 unless it
says otherwise.

## What the card built

- **RG3 for the BCM2712** (`vmlab-hv-vmm/src/raspi/pcie.rs`). The host of
  RC5 has two register forms now (`Form`, `BrcmPcie::bcm2711` and
  `BrcmPcie::bcm2712`). The BCM2712 form at `0x10_0012_0000` is the
  BCM2711 form with these differences:
  - Its root port is `14e4:2712`, revision `0x21`, on a link of 5.0 GT/s
    x4.
  - PERST# is `PERSTB` of `PCIE_CTRL` (`0x4064`, bit 2). The bridge reset
    is a line of the SoC's reset controller (a T2 file since RC14), so
    the link is up when `PERSTB` is set.
  - It has no MSI controller of its own. Its `0x4500` block is plain
    registers.
  - It has up to ten inbound windows. Each window is an `RC_BARn` (the PCI
    address and its size code) beside a `UBUS_BARn_CONFIG_REMAP` (the CPU
    address and the access enable).
  - Both forms now decode the four outbound windows. The Pi 5 tree uses
    two of them: CPU `0x1f_0000_0000` (4 GiB) to PCI 0, and CPU
    `0x1c_0000_0000` (12 GiB, prefetchable) to PCI `0x4_0000_0000`. The
    machine maps both CPU ranges.
- **The MIP** (`raspi/mip.rs`). There are two, at `0x10_0013_0000` and
  `0x10_0013_1000`. MIP0 maps vectors 0 to 63 to SPIs 128 to 191. MIP1
  maps vectors 8 to 15 to SPIs 255 to 262. These come from the
  `msi-ranges` and `brcm,msi-offset` of the tree.
  - A function writes its MSI-X message to PCI `0xff_ffff_f000`. The
    host's third inbound window maps that address onto MIP0's block, so
    the write lands on `RAISE` and its data is the vector (`MsiRouter`, the
    `MsiSink` of RP1).
  - An edge vector that the host does not mask pulses its SPI. A vector
    that the host masks stays raised and signals when it is unmasked. A
    level vector holds its SPI until `CLEAR`.
  - The configuration and the two masks are kept. The status registers
    read the raised vectors that each mask lets through.
- **RP1 as a PCI function** (`vmlab-hv-devices/src/rp1/`). It is
  `1de4:0001`, revision 2, class `0x020000`, at bus 1, device 0, behind
  the root port.
  - Its configuration space has PM, MSI-X (64 vectors, the table at BAR 0
    offset 0 and the pending bits at `0x2000`) and a PCI Express endpoint
    capability of 5.0 GT/s x4.
  - It has three BARs: 16 KiB (MSI-X), 4 MiB (the peripherals) and 64 KiB
    (the SRAM).
  - Each interrupt of RP1 is the MSI-X vector of its number in the
    `interrupts` of the tree. Its `MSIX_CFG` register is in the
    `PCIE_APBS` block (BAR 1 `0x108000`, with set and clear aliases at
    `+0x800` and `+0xc00`). `ENABLE` lets it signal, and `IACK_EN` makes it
    a level interrupt that signals again only after `IACK`. A masked
    vector is held in the pending bits. RC16's peripherals drive these
    lines through `Interrupts::line`, which takes no lock of the function.
  - The system information block reads the chip ID of a C0 RP1
    (`0x20001927`) on an ASIC.
  - Everything else in BAR 1, and all of BAR 2, is tier T3. The first
    access to each page is logged.
- **RP1's clocks and GPIO as T2** (`rp1/files.rs`). In the clocks block
  (`0x18000`, `0x10038` bytes):
  - each PLL's `CS` reads `LOCK`;
  - its secondary and tertiary dividers read `IMPL`;
  - its primary divider starts at 5 and 1;
  - the `STATUS` of each of the eight frequency counters reads `DONE` and
    never `RUNNING`.

  The GPIO, RIO and pad banks (`0xd0000`, `0x30000` bytes) keep what is
  written through RP1's atomic aliases (XOR `+0x1000`, set `+0x2000`,
  clear `+0x3000`). A RIO bank's `IN` reads the pins that are outputs and
  driven high, an input reads 0 (RQ1), and the status of each pin and of
  each bank reads 0.
- **A memory BAR at PCI 0** (`pci.rs`). The `ranges` of the tree's `rp1`
  node put BAR 1 at PCI address 0, and Linux assigns it there. Until now
  `PciRoot` treated address 0 as unassigned. `PciRoot::raspi5()` is the
  root of `virt` with `mmio_at_zero`, so that a memory BAR at 0 decodes
  while memory decoding is on. No other machine sets it.
- **The machine** (`raspi.rs`). The Pi 5 has the host, the two MIPs, the
  two windows and RP1. The map of `models_on` names them. A machine reset
  resets the host, the MIPs and RP1, and puts back the root's BARs.

## RU6: what the two drivers wait on

These are from Linux's `pcie-brcmstb.c` and `clk-rp1.c` (RS7, under Q2):

- **The BCM2712 PCIe driver**:
  - It reads the root complex bit of `PCIE_MISC_PCIE_STATUS` (`0x4068`,
    bit 7) and refuses the host without it, with `-EINVAL`. That was the
    `failed with error -22` of RC14, where the block was T3.
  - After `PERSTB` it polls the same register for the physical link and
    the data link (bits 4 and 5) for up to 200 ms, then fails with `link
    down`.
  - Its BCM2712 post-setup writes seven SerDes registers through MDIO and
    polls the write's done bit (`0x1104`, bit 31) each time.
  - It reads `AXI_INTF_CTRL` (`0x416c`) for the QoS fix bit.
  - The `rescal` reset's status bit (RC14's T2) is the last thing it
    waits on.
- **The RP1 clock driver**:
  - Each PLL's `CS.LOCK` (bit 31), for 100 ms in `rp1_pll_core_on`.
  - Each clock that turns on is measured through a frequency counter. The
    driver waits 100 ms for `RUNNING` (bit 8) to clear, then 100 ms for
    `DONE` (bit 4), and logs `FC0 ... timeout` if it does not come.
  - It warns without `IMPL` (bit 31) on a PLL's secondary divider.
  - At its probe it logs an error for a primary divider of 0.
- **The `rp1` driver** needs a BAR 1 larger than 64 KiB, the chip ID
  `0x20001927` and 61 MSI-X vectors. It writes `MSIX_CFG` and waits on
  nothing.
- **`pinctrl-rp1`** waits on nothing.

## Sources read

- RS3: the nodes `pcie@1000120000` (`ranges`, `dma-ranges`, `msi-parent`,
  `resets`, `interrupts`), `msi-controller@1000130000` and `@1000131000`,
  and `rp1` with its children, of `bcm2712-rpi-5-b.dtb` from the pinned
  Raspberry Pi OS image.
- RS7, under Q2: Linux's `drivers/pci/controller/pcie-brcmstb.c`,
  `drivers/irqchip/irq-bcm2712-mip.c`, `drivers/mfd/rp1.c`,
  `drivers/clk/clk-rp1.c`, `drivers/pinctrl/pinctrl-rp1.c`,
  `include/dt-bindings/mfd/rp1.h` and `include/linux/rp1_platform.h` of
  the `rpi-6.12.y` branch. They were read for the registers that the
  drivers write and wait on, and nothing was copied.
- RS4: the PCI Express base specification, for the configuration space and
  the MSI-X capability.
- *From memory*: the root port's revision `0x21` and RP1's three BAR sizes
  as a Pi 5 shows them.

No QEMU source was read: QEMU has no BCM2712. No file under `target/arm`
was read (X1).

## The proofs of the row

### Unit tests

All of these run inside `just ci::check`:

- `rp1/tests.rs` (6 tests):
  - the function's identity, its capability chain and its BARs;
  - the chip ID;
  - an edge interrupt through `MSIX_CFG`, including its clear alias;
  - a level interrupt that signals again only after `IACK`;
  - a masked vector held pending until the vector or the function is
    unmasked, and the reset;
  - the PLL lock, the dividers and the frequency counters of the clocks;
  - the GPIO banks through their aliases, the RIO's `IN`, the pads, and
    the T3 rest.
- `raspi/pcie/tests.rs`, three new tests:
  - The BCM2712 root port comes up with `PERSTB` on an x4 link, and not
    with the BCM2711's reset bits.
  - RP1 answers through the data window. Its BAR 1 is sized, placed at
    PCI 0 and read through the CPU's window. The inbound windows decode as
    the driver writes them, and a reset takes them down.
  - An interrupt of RP1 goes through MSI-X, the inbound window and MIP0 to
    exactly its SPI. It is held while the MIP masks it, delivered at the
    unmask, and lost without the inbound window.
- `raspi/tests.rs`, one new test: on the machine, a kernel of words
  releases `PERSTB`, finds `1de4:0001`, places BAR 1 at PCI 0 and reads
  the chip ID at the CPU's `0x1f_0000_0000`. RC14's machine test now
  expects all ones from RP1's window before the host maps it, and the map
  test names the host, the MIPs and the windows.

### S1: the `rp1` driver binds, with no probe error for it

`just raspi-s1-pi5` (`s1_raspi5.rs`, outside `just ci::check` because its
inputs are fetched) boots both pinned images on a Pi 5 of 4 GiB to the
login, on the release build. Both tests passed: Raspberry Pi OS Lite in
44.6 s and Ubuntu Server in 55.7 s.

Raspberry Pi OS prints the drivers' lines. The test asserts these lines:

```
brcm-pcie 1000120000.pcie: link up, 5.0 GT/s PCIe x4 (!SSC)
pci 0002:00:00.0: [14e4:2712] type 01 class 0x060400 PCIe Root Port
pci 0002:01:00.0: [1de4:0001] type 00 class 0x020000 PCIe Endpoint
rp1 0002:01:00.0: bar1 len 0x400000, start 0x1f00000000, end 0x1f003fffff, flags, 0x40200
rp1 0002:01:00.0: chip_id 0x20001927
```

The test also checks that no line of `brcm-pcie`, the root port, RP1's
PCI function, `rp1`, its clocks, its GPIO or the MIP says error, fail,
timeout or can't. It checks that no frequency counter timed out and that
every PLL locked. No such line is in the log. The log also has these:

- The three inbound windows of the tree:
  - `IB MEM 0x1f00000000..0x1f003fffff -> 0x0000000000`
  - `IB MEM 0x0000000000..0x0fffffffff -> 0x1000000000`
  - `IB MEM 0x1000130000..0x1000130fff -> 0xfffffff000`
- The BARs in the layout of a real Pi 5: BAR 1 at `0x1f00000000`, BAR 2
  at `0x1f00400000`, BAR 0 at `0x1f00410000`.
- `input: pwr_button`, the GPIO key on RP1's bank. In RC14 its probe
  failed with `Unable to get irq number for GPIO 0`.

Ubuntu's host and `rp1` drivers are modules, and its console does not
print their lines. RP1's peripherals probe there too (`dwc3
1f00200000.usb`, which the test asserts). Only the bound `rp1` driver
makes them probe. The same scan finds no failing line.

These lines of RP1's peripherals are in both logs. Each one is expected:

| Line | Reason |
|---|---|
| `macb 1f00100000.ethernet: probe with driver macb failed with error -5` | The Cadence GEM is RC16's. Its block is T3 here. |
| `dwc3 1f00200000.usb: this is not a DesignWare USB3 DRD Core` (and `300000`) | The DWC3 front end is RC16's. |
| `rp1-pio 1f00178000.pio: failed to contact RP1 firmware` (Raspberry Pi OS), then `probe ... failed with error -2` | The PIO is T3 (RD4). It depends on RP1's firmware, which waits on the T3 mailbox. Card #1566 removed the probe from later boots. |
| `pci 0002:01:00.0: BAR 0 [mem 0x1f00000000-0x1f00003fff]` before the assignment | RP1's BARs read 0 until Linux assigns them. A real Pi 5's firmware leaves its own assignment. |

## Measurements

- **Speed (the bench pin of #1205).** The aarch64 boot row (`bench/run.py
  --backend vmlab-hv --arch aarch64 --vcpus 1 --suite boot --guest
  debian-13 --repeats 3 --cpus 14-15,30-31`, release builds, the AAVMF
  pair of `/usr/share/AAVMF`), before on `1b677e46` (`next`) and after on
  this card's code, given with `--hv-bin`, in two rounds: before then
  after, and after then before (`b1398/bench2.sh` on helios). The rows are
  not in `hv/bench/history`. The load average was 5.0 to 6.4 (32 CPUs).

  | Round | Before `boot_to_agent_ready` (s, median of 3) | After | Before `boot_mips` | After |
  |---|---|---|---|---|
  | 1 (before first) | 31.15 (31.15, 32.26, 30.73) | 30.78 (30.71, 30.78, 30.83) | 576.28 | 581.78 |
  | 2 (after first) | 31.02 (32.27, 30.70, 31.02) | 30.85 (32.30, 30.85, 30.81) | 577.52 | 581.04 |

  The two sides are within 0.4 s and 1 % of each other in both rounds,
  inside the spread of the repeats, so no slowdown is seen. On `virt` the
  card changes one condition in `PciRoot`'s decode of a memory BAR.
- **Boot to the login** on four vCPUs with the release build: 44.6 s for
  Raspberry Pi OS Lite and 55.7 s and 64.7 s for Ubuntu Server. RC14
  measured 43.1 to 47.7 s and 55.8 to 65.2 s without RP1, so RP1 adds no
  measurable time.

## Status of the proofs of RC15

| Proof | Status |
|---|---|
| Unit tests | Hold: 6 of RP1, 3 of the host and the MIP, 1 on the machine, in `just ci::check`. |
| S1: the `rp1` driver binds | Holds (`just raspi-s1-pi5`). Raspberry Pi OS prints `rp1 0002:01:00.0: chip_id 0x20001927`. On Ubuntu, RP1's peripherals probe. |
| S1: no probe error for it | Holds: no failing line of the host, `rp1`, its clocks, its GPIO or the MIP in either log. |
| RU6 | Answered above. |

## Left for later cards

- **RC16.** The GEM, DWC3 and RP1's PL011 hang from `Interrupts::line`.
  Their DMA must go through the host's inbound windows: RAM is at PCI
  `0x10_0000_0000`, and `pcie::Inbound::translate` gives the CPU address.
- **RC17.** Snapshots of the host, the MIPs and RP1. B3 still refuses
  snapshots.

## RP1 PIO boot follow-up (card #1566)

RF6 sets `status = "disabled"` on B3's RP1 PIO and RP1 firmware nodes.
The firmware driver sends its own version request during probe, so the
firmware node must also be disabled to skip the mailbox wait. The change
follows the disabled PIO status in the base RP1 tree.
[RP1 device tree](https://github.com/raspberrypi/linux/blob/rpi-6.12.y/arch/arm64/boot/dts/broadcom/rp1.dtsi),
[RP1 firmware driver](https://github.com/raspberrypi/linux/blob/rpi-6.12.y/drivers/firmware/rp1-fw.c).

On helios, the Raspberry Pi OS Lite S1 test ran a release build on a Pi 5
with four vCPUs, 4 GiB RAM and a fresh SD overlay on the same pinned image
for each run. The logs are in `b1566/before.log` and `b1566/after.log`.

| Pi OS Lite log | Before (`a13a04959`) | After (`64a3d8238`) |
|---|---:|---:|
| Guest timestamp of `Run /init` | 2.044312 s | 2.028310 s |
| Guest timestamp of `rp1-pio ... failed to contact RP1 firmware` | 4.468889 s | No PIO probe |
| Host elapsed time to serial login | 66.2 s | 48.1 s |

The baseline printed the PIO failure 2.425 s after starting `/init`.
With RF6, the firmware log records both nodes disabled and the guest log
has no PIO or RP1 firmware probe. The host times are single observations
on a shared host and include work beyond the mailbox wait.

The firmware regression test checks both nodes in the tree handed to the
kernel. The Pi 5 S1 login tests check for the absence of both probes and
still check that RP1 binds.
