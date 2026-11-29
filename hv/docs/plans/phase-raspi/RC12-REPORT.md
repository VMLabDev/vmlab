---
slug: phase-raspi-rc12
kind: verification
created: 2026-11-29
card: 1332
---

# RC12 of phase raspi: the DWC2 host, the hub, and the USB network devices (B1)

The verification report of row RC12 of `DESIGN.md`. The codes are those of
the design. Every number is *measured* on helios (QEMU 11.1.3) on
2026-11-29 unless it says otherwise.

## What the card built

- **The DWC2 in host mode** (`vmlab-hv-devices/src/usb/dwc2.rs`, RD3) at
  `0x3f98_0000` on GPU interrupt 9: one root port, eight host channels,
  buffer DMA through the bus alias of RAM; control, bulk and interrupt
  transfers, no isochronous transfer, no device mode, no FIFO mode. A
  channel runs its whole transfer when the guest enables it, against the
  device at its address, found through the hubs on the root port. A NAKed
  control or bulk transfer keeps the channel enabled and the machine's
  millisecond poll asks again, as the core retries a non-periodic transfer
  in DMA mode; a NAKed interrupt transfer halts with NAK. An address that
  no device has halts with a transaction error. The frame number counts
  microframes on the machine's clock, and the poll raises the start of
  frame when it moved (at most once a millisecond). Port reset, enable,
  disable, connect detect and the port interrupt; the core soft reset and
  the FIFO flushes end at once.
- **The MPHI** (`bcm2835/mphi.rs`) at `0x3f00_6000` on GPU interrupt 32,
  the "soft" interrupt of the USB node, through which Raspberry Pi OS's
  `dwc_otg` wakes its slow handler from its fast one: a write of OUTDDB
  raises it, a write of INTSTAT with bit 16 drops it.
- **RG5: USB devices apart from the xHCI.** The smallest change to the
  device trait of `usb/mod.rs`: one default method,
  `UsbDevice::downstream(&mut self) -> Vec<&mut Attached>`, a hub's devices
  on its enabled ports. Beside it a new type, `usb::Attached`
  (`usb/attached.rs`): a device, the address that SET_ADDRESS gave it, and
  the stage of its control transfer, which a controller that addresses its
  devices itself moves in three transactions (SETUP, data, status); the
  seam itself still takes a whole control transfer. `Attached::find`
  walks the hubs by address. The keyboard and the tablet of `usb/` work on
  the DWC2 unchanged, at high speed.
- **The hub** (`usb/hub.rs`): a USB 2.0 high-speed hub with per-port
  power, the port status and change bits, the status change endpoint, a
  port reset that completes at once, and the transaction translator's
  requests acknowledged (every device behind it is high speed, so no split
  transaction is ever made). Two identities: the LAN9514's (`0424:9514`,
  five ports) and the LAN7515's (`0424:2514`, four ports).
- **The LAN9514's network function** (`usb/net/smsc95xx.rs`,
  `0424:ec00`): the register file behind vendor requests 0xa0 and 0xa1,
  the lite reset and the PHY reset, the EEPROM with the MAC, MII access to
  its PHY, TX command words A and B with the checksum preamble, RX status
  words with the receive offset of HW_CFG, the FCS and the receive
  checksum after it, several frames per transfer when HW_CFG asks.
- **The LAN7800** (`usb/net/lan78xx.rs`, `0424:7800`): its register file
  behind the same requests, the block enables and their disabled bits, the
  FIFO resets, the data port, the blank EEPROM, MII access to its Gigabit
  PHY, TX command words with IP and TCP/UDP checksum insertion and large
  send (segmentation at the MSS), RX command words A, B and C.
- What both share (`usb/net/mod.rs`): the side of the `Link` that keeps
  received frames for the bulk IN endpoint, the standard requests, the
  clause 22 PHY whose identifier matches no Linux driver (the guest binds
  the generic one, which polls), the checksum and segmentation offloads.
- **The Pi 3B's USB** (`vmlab-hv-vmm/src/raspi.rs`, `b1_usb`): the
  LAN9514's hub on the root port, its network function on port 1, the
  keyboard on port 2 and the tablet on port 3. The machine's one NIC is
  `model = "lan9514"` on the stream attachment; `model = "lan7800"` puts
  the 3B+'s network in its place (a LAN7515 hub whose port 1 has the
  second LAN7515 hub with the LAN7800 on its port 1), so that the LAN7800
  is proven before the 3B+ board exists (RC13). Without a NIC the function
  is there with no cable. A Pi 3B now serves its display sockets and
  advertises the input capability: keys and the pointer go to the hub's
  keyboard and tablet. A machine reset resets the DWC2, the hub and its
  devices, and the MPHI.
- **An initial RAM disk on a direct boot** (RF8): `initrd` beside `dtb`
  loads at `0x0a00_0000` (at most 256 MiB), and the machine writes
  `linux,initrd-start` and `-end` into `/chosen` of the tree it loads.
  The S1 below needs it, as the Pi 3B has no SD card until RC11.

Shared interfaces changed: `UsbDevice` has the default method
`downstream`; `usb::Attached` is new; `NicModel` has two variants,
`Lan9514` and `Lan7800` (pc refuses both, as it refuses GENET); `VmShared`
has a `dwc2` beside `xhci`; a raspi kernel boot accepts `initrd`.

## Sources read

RS4 and RS5 *from memory*: the LAN9514 and LAN7800 data sheets, the BSD
`dwc_otg` drivers and Linux's `dwc2`, `dwc_otg`, `smsc95xx` and `lan78xx`
for the register layouts. One file was opened: FreeBSD's
`sys/dev/usb/net/if_smsc.c` (BSD licence, RS5), read for how a guest walks
the LAN9514's bulk IN transfer (the status word, the receive offset, the
FCS and the checksum behind it, the alignment of the next frame); nothing
was copied. USB 2.0 chapters 8, 9 and 11. RS3: the tree
`bcm2710-rpi-3-b.dtb` of the image (the USB node's two register ranges and
two interrupts, `usb1@1` and `ethernet@1`). RS6: QEMU's `raspi3b` through
qtest. No QEMU source was read, and no file under `target/arm` (X1).

## The proofs of the row

### RO1 for the DWC2

`just raspi3b-usb-oracle` (`scripts/raspi3b-usb-oracle.py`) drives QEMU's
`raspi3b` with `accel=qtest` and a `usb-tablet`: the reset value of every
register, what each keeps of a write of all ones and of zero, the write-one
clear bits, the core soft reset and the FIFO flushes, the interrupt line
under GAHBCFG and GINTMSK, the root port's connect, reset, enable and
disable, the halt of an idle channel, and in buffer DMA mode the control
transfers GET_DESCRIPTOR (device, 18 bytes in three packets),
SET_ADDRESS, GET_DESCRIPTOR (configuration), SET_CONFIGURATION and a hub
class request, an interrupt endpoint with data and with nothing to say
(NAK), and a stall; with every byte that a channel wrote read back from
RAM. A second run records the MPHI. The vectors are
`docs/hwref/raspi3b-usb-oracle.json` (dwc2 542 steps, mphi 57).
`usb/dwc2/oracle.rs` replays them inside `just ci::check`: every read,
every byte of RAM, and the interrupt line after every read and memory
read. Both pass with **one allowed difference**: QEMU's line stays high
after the driver clears GAHBCFG's global mask, until the interrupt status
next changes; ours drops at once, as the mask is defined.

What the recording settled, each now a property of our model:

1. QEMU puts a `usb-hub` of its own (`0409:55aa`, full speed) between the
   DWC2 and a `usb-tablet`: the device on the root port is that hub, which
   the replay's fixture answers as QEMU's did.
2. The identity: `GSNPSID` `0x4f54294a`, `GHWCFG2` `0x250dc016` (internal
   DMA, eight channels), `GHWCFG3` `0x10000044`, `GHWCFG1` and `GHWCFG4` 0.
3. A completed transfer reads HCINT `0x3` (XferCompl and ChHltd, no ACK),
   a NAKed interrupt transfer `0x12`, a stall `0xa`; HCDMA advances by the
   bytes moved; the channel leaves the data PID as written and counts no
   packet for a zero-length one. Our model does the same: the devices on
   this seam check no data toggle, and Linux reads a transfer's length
   from XferSize.
4. The host channel interrupt of GINTSTS follows a channel's interrupt
   through HAINTMSK when the channel's interrupt changes, not when HAINTMSK
   alone does; HAINT is not gated by HAINTMSK.
5. The end of a port reset enables the port at once and sets the enable
   change; a write of the enable bit disables the port without it.
6. QEMU spreads the packets of a transfer over its frames, leaves a data
   stage longer than the device has unfinished, and leaves a channel to an
   address that nobody has enabled forever: the recording avoids the last
   two and reads a channel only ten milliseconds after it is enabled. Ours
   runs the whole transfer at the enable and halts an unanswered one with
   a transaction error.

Unit tests beside it (`usb/dwc2/tests.rs`, `usb/hub.rs`,
`usb/attached.rs`, `usb/net/tests.rs`, 13 tests): the board's hub, a
keyboard and the network function enumerated through channel
registers as `dwc_otg` does; a key typed reaching the interrupt endpoint;
a bulk IN that NAKs waiting on its channel until a frame arrives, and a
halt ending the wait; a device behind two hubs found by address; the
LAN9514's registers, EEPROM and PHY, a frame sent with its checksum
inserted from the preamble, received frames packed as the guest walks
them; the LAN7800's resets, block bits, a transfer of two frames with
checksums inserted, received frames behind three command words; large
send cutting a TCP frame at the MSS. `raspi/tests.rs` adds a guest program
on the Pi 3B that raises the DWC2's and the MPHI's GPU interrupts through
the legacy controller, the validation of the Pi 3B's NIC, and the initrd
of a direct boot.

### S1: a DHCP lease, the transfer test of RC6, and keys at the console

`just raspi3b-usb-s1` (hv/) takes the image of RC2's S1 (Raspberry Pi OS
Lite 64-bit `2026-10-06-raspios-trixie-arm64-lite`), its `kernel8.img`,
its `initramfs8` and its `bcm2710-rpi-3-b.dtb` as QEMU's `raspi3b` hands it
to the kernel (`scripts/raspi3b-usb-inputs.sh`, which also writes the
`local-mac-address` of the network node, as the firmware does, RF5). The
test boots the Pi 3B (release build, 4 vCPUs, 1 GiB) into that RAM disk
with busybox's shell on the PL011 (`rdinit=/bin/sh`), with one NIC on a
switch socket that the test hosts (the DHCP server and TCP peer of RC6).
At the shell klibc's `ipconfig` asks for the lease, busybox's `nc` sends
100 MiB of `/dev/urandom` to the peer's sink and reads 100 MiB of its
source into `sha256sum`, and then Alt+SysRq+H is typed on the hub's USB
keyboard over the display socket. Result, commit `ddbc6e51` (the
last fix of the models): 2 passed in 55.7 s.

| Step | LAN9514 (`smsc95xx`) | LAN7800 behind two hubs (`lan78xx`) |
|---|---|---|
| The shell | 5.6 s after the start | 5.6 s |
| `eth0` | 7.1 s | 7.1 s |
| The lease (`10.42.0.50`, to `b8:27:eb:76:6d:01`) | 9.0 s | 12.0 s |
| Up, guest to host, 104,857,600 bytes | 6.3 s (15.9 MiB/s), SHA-256 equal on both ends | 6.2 s (16.1 MiB/s), equal |
| Down, host to guest | 4.5 s (22.1 MiB/s), equal | 3.0 s (33.1 MiB/s), equal |
| Guest `rx_errors`, `tx_errors`, `rx_dropped` | 0, 0, 0 | 0, 0, 0 |
| Segments with a wrong checksum at the peer | 0 | 0 |
| Retransmissions of the peer | 180 | 0 |
| Alt+SysRq+H | `sysrq: HELP` on the console | `sysrq: HELP` |

The kernel log: `dwc_otg 3f980000.usb: DWC OTG Controller`, `hub 1-1:1.0:
5 ports detected`, `usb 1-1.1: New USB device found, idVendor=0424,
idProduct=ec00`, `smsc95xx 1-1.1:1.0 eth0: register 'smsc95xx' at
usb-3f980000.usb-1.1, smsc95xx USB 2.0 Ethernet, b8:27:eb:76:6d:01`,
`smsc95xx 1-1.1:1.0 eth0: Link is Up - 100Mbps/Full`, `input: QEMU QEMU
USB Keyboard as .../1-1.2:1.0/...`, `input: QEMU QEMU USB Tablet as
.../1-1.3:1.0/...`; with the LAN7800, `hub 1-1.1:1.0: 4 ports detected`,
`usb 1-1.1.1: New USB device found, idVendor=0424, idProduct=7800`,
`lan78xx 1-1.1.1:1.0 eth0: Link is Up - 1Gbps/Full`. The test fails on any
line of `dwc_otg`, the hubs or the two drivers that names an error, and
there is none. The driver runs with its defaults: `dwc_otg: FIQ enabled`,
`NAK holdoff enabled`, `FIQ split-transaction FSM enabled` (the FIQ is
simulated with an IRQ on arm64; the MPHI carries its hand-over).

## Findings

1. **The last frame of a LAN9514 transfer has no padding after it.** With
   four bytes of padding after every frame, Linux counted a length error
   for each transfer (`rx_length_errors` 11,000 to 13,000 a run, 3,044
   retransmissions of the peer): when the last frame does not end the
   transfer, the driver hands the rest on as a frame of its own. Every
   frame but the last is padded.
2. **The LAN9514's receive checksum follows the FCS**, not the frame:
   before the fix the guest printed `hw csum failure`.
3. **Linux's `lan78xx` reads the EEPROM** even when RX_ADDRL and RX_ADDRH
   hold a valid MAC; an EEPROM that times out makes it warn. It reads
   blank (0xff) now.
4. **`dwc_otg` asks a bulk IN of the LAN9514 for 2,560 bytes** (five
   packets: Raspberry Pi OS's `smsc95xx` sizes its receive URBs so), so a
   transfer carries one or two full frames.

## Measurements

- **Speed (the bench pin of #1205).** The aarch64 boot row (`bench/run.py
  --backend vmlab-hv --arch aarch64 --vcpus 1 --suite boot --guest
  debian-13 --repeats 3 --cpus 14-15,30-31`, release builds, the AAVMF
  pair of `VMLAB_HV_FIRMWARE_DIR_AARCH64`), before on `a99a4d65` (`next`)
  and after on this card's code, given with `--hv-bin`, in two rounds:
  before then after, and after then before. The rows are not in
  `hv/bench/history`: the script records the commit of the checkout it
  runs from, which was this card's for both binaries.

  | Round | Before `boot_to_agent_ready` (s, median of 3) | After | Before `boot_mips` | After |
  |---|---|---|---|---|
  | 1 (before first) | 38.11 (38.11, 36.23, 48.29) | 49.64 (36.52, 49.64, 49.67) | 472.49 | 368.25 |
  | 2 (after first) | 48.26 (48.26, 96.53, 42.08) | 41.65 (44.70, 36.33, 41.65) | 373.82 | 431.88 |

  The load average was 9 to 11 at the start of each row (32 CPUs), with
  other cards' builds and VMs running. Each side has repeats from 36 s to
  above 48 s and its fastest repeat at 36.2 to 36.5 s, and the order of the
  rounds decides which side is faster: no slowdown is seen. The `virt`
  path has no change of this card but a field of `VmShared` and the input
  route that it does not take.
- **The S1 transfers** (above): 15.9 MiB/s up and 22.1 MiB/s down through
  the LAN9514, 16.1 and 33.1 MiB/s through the LAN7800, four vCPUs.

## Differences from the board

- The hubs are single-TT (the LAN9514's is multi-TT); no transaction
  translator is used, as every device behind them is high speed.
- The PHYs' identifiers match no Linux PHY driver: the guest binds its
  generic driver, which polls; the interrupt endpoints report nothing.
- No wake-on-LAN, statistics (0), VLAN filtering, or multicast hash and
  perfect filters (multicast passes).
- The DWC2 runs a whole transfer at once and raises the start of frame at
  most once a millisecond.
- A Raspberry Pi takes no snapshot yet (RG7, RC13): the DWC2, the hub and
  the network functions refuse to save.

## Status of the proofs of RC12

| Proof | Status |
|---|---|
| RO1 for the DWC2 | Holds: two replays in `just ci::check` (the DWC2 and the MPHI), one allowed difference. |
| S1: a DHCP lease and the transfer test of RC6 | Holds through the LAN9514 and through the LAN7800 (`just raspi3b-usb-s1`, outside `just ci::check`: its inputs are fetched). |
| S1: keys arrive at the console | Holds: Alt+SysRq+H on the hub's USB keyboard prints the help of SysRq. |
| Speed before and after (#1205) | No slowdown seen in two alternating rounds on a loaded host (above). |

## The merge bar

`just ci::check` on helios (`stc check card-1332`) at `e70fe36c` exited 0:
5,614 passed, 0 failed, 269 ignored over the libtest reports (`main` 2,952,
`hv` 2,227, `wscript` 123, the guest and agent steps 305, `tap` 7). This
report's later commits change documents only; the check of the last commit
is in the card's result.

## Left for later cards

RC11 (SDHOST, so the S1 boots from the card), RC13 (the 3B+ and the other
boards of B1 with their USB tables, the 3A+ and Zero 2 W with a generic hub,
RG7 for the DWC2, the hub and the functions), and the RNG and the thermal
sensor of B1.
