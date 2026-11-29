---
slug: phase-raspi-rc5
kind: verification
created: 2026-11-29
card: 1279
---

# RC5 of phase raspi: the PCIe host and the VL805 (B2)

The verification report of row RC5 of `DESIGN.md`. The codes are those of
the design. Every number is *measured* on helios on 2026-11-29 unless it
says otherwise.

## What the card built

- **RG3 for the BCM2711** (`vmlab-hv-vmm/src/raspi/pcie.rs`). The PCIe
  host at `0xfd50_0000` as a front end of the existing `PciRoot`, whose
  bus 0 is the root port's secondary bus. The root port is modelled in
  the host: its type 1 header in the first 4 KiB of the register block
  (`14e4:2711`, the class code that the driver writes through
  `0x043c`, bus 1 behind bus 0 after a reset, the memory window, no BAR,
  no I/O and no prefetchable window), a power management capability
  (PME# from D0 and D3hot) and a PCI Express capability of a root port
  whose link status reads 5.0 GT/s x1 with the data link layer active.
  The function behind it is reached through the index register
  (`0x9000`: bus, device, function) and the 4 KiB data window
  (`0x8000`), only when the link is up and the bus is the root port's
  secondary bus. The link is up when the bridge reset and PERST# of
  `0x9210` are both released; `0x4068` reads the root complex mode
  always and the link bits with the link. The SerDes behind MDIO
  (`0x1100` to `0x1108`) keeps what is written and reports SSC and the
  PLL locked, so the driver says `(SSC)`. One outbound window
  (`0x400c`, `0x4010`, `0x4070`, `0x4080`, `0x4084`) maps the CPU's
  `0x6_0000_0000` (1 GiB, the `ranges` of the tree) onto PCI memory;
  an access outside it, or that no BAR takes, reads all ones. The MSI
  controller of 32 vectors (`0x4044` to `0x404c` for the address and the
  data match, `0x4500` to `0x4514` for status, set, clear and the mask,
  `0x4060` for the end of an interrupt) raises SPI 148 while a vector is
  raised and unmasked. INTA of the function is SPI 143 (the
  `interrupt-map`).
- **The VL805** on bus 1, device 0: the existing xHCI function
  presenting VIA Labs' IDs `1106:3483` (subsystem the same, revision 1)
  as a PCI Express Endpoint, through `XhciController::present_as` and
  `PciIdentity` (a shared type: one new method and one new struct, kept
  across a reset of the controller). It carries the USB keyboard on its
  first port and the tablet on its second, as `virt` does. Linux binds
  `xhci_hcd` on it, applies its VL805 quirks and its ASPM fixup, and
  uses MSI-X through the host (`BRCM-PCI-MSIX-0000:01:00.0`).
- **`NOTIFY_XHCI_RESET`** (`0x0003_0058`) succeeded since RC1; a unit
  test of the property interface now holds it.
- **Input over the display socket.** A Raspberry Pi serves
  `display.sock` and `vnc.sock` beside its control socket at the
  defaults, without a `display` in its description, and its control
  socket reports `input`. The screen is the placeholder until RC4 brings
  the framebuffer: the display server now shows the placeholder when a
  machine has no video device, where it failed to start before. The
  control protocol has no key command: keys reach a machine over the
  display socket, the input path of vmlab-hv. The row says "the control
  socket"; the proof below types over the display socket beside it.
- **Remote wakeup of a USB HID device** (`usb/xhci.rs`, `usb/mod.rs`).
  Raspberry Pi OS lets the keyboard autosuspend (its `power/control`
  is `auto`), so its port sits in U3 and the xHCI never polled it again:
  the keys typed in the first S1 run never arrived. Under
  `init=/bin/sh`, where nothing turns autosuspend on, the same keys
  printed the help of SysRq. A keyboard or tablet whose remote wakeup the
  guest enabled, and that has input waiting, now puts its suspended port
  into Resume with a port link state change event (xHCI 4.15.2), and the
  guest resumes it. `UsbDevice` gains one method with a default,
  `remote_wakeup`.

## Sources read

RS5, from memory: FreeBSD's `bcm2838_pci.c` (the register offsets of the
index and the data window, the bridge state and reset, the windows and the
MSI controller), and EDK2's `Platform/RaspberryPi` notes on the PCIe host.
RS3: the node `pcie@7d500000` of `bcm2711-rpi-4-b.dtb` from the image
(its `reg`, `ranges`, `dma-ranges`, `interrupts`, `interrupt-map`,
`msi-controller`, `brcm,enable-ssc`, the child `usb@0,0` with its firmware
reset). RS4: the PCI Express base specification (the type 1 header, the
power management and PCI Express capabilities), the xHCI specification
(4.15.2, remote wakeup of a USB2 port) and USB 2.0 (9.1.1.6). The log of a
real Pi 4B (operator, PQ5) for what the kernel prints. No QEMU source and
no Linux source was read; QEMU has no such host (RM2). No file under
`target/arm` was read (X1).

## The proofs of the row

### Unit tests of the host from RS5

`raspi/pcie/tests.rs` drives the host in the order that the drivers of RS5
drive it, with the VL805 behind it: the root port's identity, header and
capability chain; the link down in reset, up when the bridge and PERST#
are released, down again with PERST#; the VL805 through the data window
only with the link up and only at device 0 of the secondary bus, with
narrow reads; BAR 0 sized and placed through the window, and the xHCI's
capability registers read through the outbound window as the driver
programs it; an MSI raised, masked, unmasked, cleared, a write to another
address or with other data dropped, the end of an interrupt, a reset; the
SerDes into SSC through MDIO. `raspi/tests.rs` has the same at the
machine: a kernel of words takes the host out of reset, finds the VL805
and reads its CAPLENGTH through `0x6_0000_0000`. `usb/tests.rs` holds the
identity across a reset and the remote wakeup; `bcm2835/property.rs` the
reset notification.

### S1: the kernel lists the xHCI and keys arrive at the console

`just raspi-usb-s1` (`s1_raspi.rs`,
`the_vl805_lists_its_xhci_and_carries_keys_to_the_console`, outside `just
ci::check`: its inputs are fetched) boots the pinned Raspberry Pi OS Lite
of RC2 from its SD card with the image's own `bcm2711-rpi-4-b.dtb`, which
keeps the PCIe host that QEMU's `raspi4b` deletes from the tree it hands
over, edited as `scripts/raspi-sd-inputs.sh` says (the memory and command
line of RC2, `sysrq_always_enabled`, Bluetooth disabled). It runs on the
release build. The login came after 53.6 s. The log has, among the lines
the test asserts:

```
brcm-pcie fd500000.pcie: link up, 5.0 GT/s PCIe x1 (SSC)
pci 0000:00:00.0: [14e4:2711] type 01 class 0x060400 PCIe Root Port
pci 0000:00:00.0: PCI bridge to [bus 01]
pci 0000:01:00.0: [1106:3483] type 00 class 0x0c0330 PCIe Endpoint
pci 0000:01:00.0: ASPM: VL805 fixup applied
xhci_hcd 0000:01:00.0: xHCI Host Controller
hid-generic 0003:0627:0001.0001: input,hidraw0: USB HID v1.11 Keyboard [QEMU QEMU USB Keyboard] on usb-0000:01:00.0-1/input0
hid-generic 0003:0627:0001.0002: input,hidraw1: USB HID v0.01 Mouse [QEMU QEMU USB Tablet] on usb-0000:01:00.0-2/input0
```

After the login prompt the test types Alt+SysRq+H (Alt with Print Screen)
over `display.sock`, and the kernel's console prints
`sysrq: HELP : loglevel(0-9) reboot(b) ...` to the serial log at once.

### RO3 without the QEMU side

The test fails on any line of `brcm-pcie`, `pcieport`, `0000:01:00.0`,
`xhci` or the two USB buses that says error, fail, timeout or not found,
with one allowed group: `supply vpcie3v3`, `vpcie3v3aux` and `vpcie12v`
`not found, using dummy regulator`, which the log of the real Pi 4B has
too. None other is there. Against the log of the real Pi 4B, line by line
for the host and the VL805, the differences and their reasons:

| Ours | The real board | Reason |
|---|---|---|
| `IB MEM 0x0000000000..0x00bfffffff -> 0x0000000000` | `IB MEM 0x0000000000..0x01ffffffff -> 0x0400000000` | The base tree's `dma-ranges` (3 GiB at PCI 0); the firmware writes another for 8 GiB (RF5, RC3). |
| no `PME: Signaling with IRQ` and no `AER: enabled` | both, on IRQ 26 | The root port has no interrupt of its own here. |
| `BAR 0 [mem ... 0x00003fff 64bit]` | `0x00000fff` | The xHCI's BAR is 16 KiB. |
| `hcc params 0x00080001` | `0x002841eb` | The xHCI of vmlab-hv, not the VL805's silicon. |
| `PCI bridge to [bus 00]`, then `bridge configuration invalid` | `PCI bridge to [bus 01]` | Fixed: the root port starts with bus 1 behind it. |
| the keyboard and the tablet | nothing on the ports | The board's input of RD7. |

The `quirks 0x0700240000000890` of `xhci_hcd` are the real board's.

## Measurements

- **Speed (the bench pin of #1205).** The aarch64 boot row (`bench/run.py
  --backend vmlab-hv --arch aarch64 --vcpus 1 --suite boot --guest
  debian-13 --repeats 3 --cpus 14-15,30-31`, release builds, the AAVMF
  pair of `VMLAB_HV_FIRMWARE_DIR_AARCH64`), before on `063eadda` (`next`)
  and after on `262af7d9` (this card's code), in two rounds: before then
  after, and after then before. The eight rows are in
  `hv/bench/history/aarch64.jsonl`.

  | Round | Before `boot_to_agent_ready` (s, median of 3) | After | Before `boot_mips` | After |
  |---|---|---|---|---|
  | 1 (before first) | 33.83 (33.83, 33.83, 33.27) | 36.26 (33.33, 36.26, 41.41) | 530.44 | 498.71 |
  | 2 (after first) | 37.24 (40.14, 35.03, 37.24) | 36.35 (34.17, 36.35, 42.10) | 482.56 | 497.53 |

  The load average was 12.2, 7.1, 7.5 and 6.9 at the start of the four
  rows (32 CPUs); other cards' builds and VMs ran on helios. Each side
  has repeats from 33 s to above 40 s, and the order of the rounds does
  not decide which side is faster: the change does not move the row
  beyond that noise. On the `virt` path the card adds a scan of eight
  root ports for a remote wakeup to each poll of the xHCI.
- **The Pi 4B to the login** with the host and the VL805: 53.6 s and
  64.1 s in two S1 runs of the release build (RC2: 47.1 s, without
  them, on another load).

## Status of the proofs of RC5

| Proof | Status |
|---|---|
| Unit tests of the host from RS5 | Hold: six host tests, one machine test, in `just ci::check`. |
| S1, the kernel lists the xHCI | Holds (`just raspi-usb-s1`): the lines above. |
| S1, keys through the socket arrive at the console | Holds over `display.sock` (the control protocol carries no keys): `sysrq: HELP` at once. |
| RO3 without the QEMU side | Holds: no probe error of the host or the xHCI; the differences above. |

## Left for later cards

The inbound window is the identity: the functions' DMA reaches RAM at the
PCI address itself, which is what the base tree's `dma-ranges` say. The
tree that the firmware writes for more than 3 GiB puts RAM at PCI
`0x4_0000_0000`; the host logs such a window once, and RC3 either keeps the
base `dma-ranges` or brings the translation. The screen behind
`display.sock` is RC4's. Snapshots of the machine with the host and the
VL805 are RC7's. The SoC xHCI of the CM4 (RG4) is RC7's.
