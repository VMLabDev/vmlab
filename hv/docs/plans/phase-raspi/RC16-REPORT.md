---
slug: phase-raspi-rc16
kind: verification
created: 2026-11-30
card: 1402
---

# RC16 of phase raspi: the network, USB and the agent UART of RP1 (B3)

The verification report of row RC16 of `DESIGN.md`. The codes are those of
the design. Every number is *measured* on helios on 2026-11-30 unless it
says otherwise.

## What the card built

- **The Cadence GEM with its PHY** (`vmlab-hv-devices/src/nic/gem/`). It
  is at RP1's BAR 1 offset `0x100000`, on interrupt 6. The guest's `macb`
  driver binds it as `Cadence GEM rev 0x00070109`.
  - The design-configuration registers describe this GEM: no PCS, the
    interrupt status cleared on read, a 64-bit bus and 64-bit DMA
    addresses, the time stamp unit, one queue, no large send offload, and
    no packet buffer. With no packet buffer the guest computes every
    checksum.
  - The receive and transmit rings use 2-, 4- or 6-word descriptors, as
    `DMACFG` sets them (`ADDR64`, `RXEXT`, `TXEXT`). The queue base
    registers read back the current descriptor.
  - It has the filters (copy all, broadcast, four specific addresses, the
    64-bit hash), the receive buffer offset and FCS removal. A frame can
    span several buffers.
  - The PHY maintenance register reaches a clause 22 PHY at address 1.
    The PHY model of RC6 is now shared, in `nic/phy.rs`.
  - Frames go through the `Link` of the other NICs. With no free receive
    buffer, the model holds the frame and raises `RXUBR` once. It looks at
    the ring again each millisecond, because the GEM has no doorbell for a
    returned buffer. A real GEM drops the frame.
- **The DWC3 front end on the xHCI core (RG4)** (`usb/dwc3.rs`). RP1 has two
  hosts, at `0x200000` and `0x300000`, on interrupts 31 and 36. In each,
  the xHCI core is at the start of the block as a platform device, as on
  the CM4 since RC7.
  - The globals that `dwc3` probes are beside it: `GSNPSID` reads a
    DWC_usb3 3.30a (*est.*), `GHWPARAMS0` says host only, and
    `GHWPARAMS3` gives UTMI and PIPE PHYs. A `DCTL` soft reset completes
    at once. The other globals keep what is written.
  - The first host has the USB keyboard and tablet, and it is the
    machine's input. The second host has no device.
- **RP1's PL011 `uart0`** at `0x30000`, on interrupt 25. It is the PL011
  model of `virt`, and it is the agent's port on com2.
  - The firmware stage names it in `/chosen/vmlab,agent-uart` and makes
    it `serial1` (RF6). The guest calls it `ttyAMA1`.
  - The machine's poll feeds what the host writes on com2 into it.
- **RP1's BAR 1 takes peripherals** (`Rp1::attach`). Each access in an
  attached peripheral's range goes to that peripheral at its own offset.
- **DMA through RP1** (`rp1::dma_memory`). The tree's `dma-ranges` put RAM
  at RP1 address `0x10_0000_0000` and at 0, and both reach PCI
  `0x10_0000_0000` and the CPU's 0. RP1's bus masters use a view of guest
  memory with each RAM region at both places.
  - The view shares the mappings of RAM. So a DMA write still tells the
    emulated CPU about its translated code.
  - The view uses the windows that the tree asks for. A guest that
    programs other inbound windows is not followed.
- **The machine** (`raspi.rs`). A Pi 5 now accepts one NIC of the new
  model `cadence_gem` (`NicModel::CadenceGem` in `vmlab-hv-proto`) and a
  com2 port. A machine reset resets the GEM, both DWC3 hosts and `uart0`.
- **The board's MAC is its NIC's** on every raspi board. The firmware
  stage writes the board's MAC into `local-mac-address`, and `macb` takes
  that value before its registers. Until now the lease went to the
  board's built-in MAC and not to the MAC of the machine's NIC. With no
  NIC the board keeps its own MAC.

## Changed shared interfaces

- `vmlab-hv-proto`: a new `NicModel::CadenceGem` (`"cadence_gem"`).
- `vmlab-hv-devices`:
  - `Rp1::attach`, `rp1::dma_memory`, and `rp1::map` and `rp1::irq` for
    the four peripherals;
  - `nic::gem` and `usb::dwc3`;
  - the PHY moved from `genet` to `nic::phy`.
- The pc machine's refusal of the Raspberry Pi NICs names the GEM too.

## Proofs

### Unit tests from RS4 (in `just ci::check`)

- `nic/gem/tests.rs`, 8 tests:
  - the identity that `macb` probes, the loopback read-back, and the ISR
    cleared on read;
  - the PHY at address 1;
  - a frame sent from two buffers with 6-word descriptors: `TCOMP`,
    `TXUBR`, `TBQP`, the wrap and `NOCRC`;
  - receive with the offset, the length, the filters and the hash;
  - a frame that spans three buffers, with its FCS;
  - a ring with no free buffer;
  - a DMA failure;
  - the reset.
- `usb/dwc3.rs`, 2 tests: the probe's globals and the soft reset, and the
  xHCI core at the start of the block.
- `rp1/tests.rs`, 2 new tests: an attached peripheral's range and its
  MSI-X vector, and the DMA view at both addresses.
- `raspi/tests.rs`, one new machine test: a kernel of words finds the
  GEM's module ID, both DWC3 IDs, the xHCI's capability registers and
  `uart0`'s flags behind RP1's window. The refusals test now expects the
  GEM as the Pi 5's NIC and accepts com2.
- The firmware stage's Pi 5 test expects `uart0` to be on, to be
  `serial1` and to be the agent's UART.

### S1 (`just raspi-s1-pi5`, outside `just ci::check`)

`rp1_carries_a_lease_100_mib_each_way_keys_and_the_agent_on_the_pi_5`
(`s1_raspi5.rs`) boots the pinned Raspberry Pi OS Lite image on a Pi 5
with 4 GiB, on the release build at `d708e910`. The machine has the GEM on
the test's switch (DHCP and the TCP peer of RC6), com2 for the agent, and
RV2's first-boot files. The first-boot helpers moved out of
`s1_raspi_acceptance.rs` into `tests/support/raspi_first_boot.rs`. It
passed in two runs at `d708e910`. The commits after it change only the
tests and this report:

| Step | Result |
|---|---|
| Serial login | 59.1 to 59.6 s |
| Keys at the console | Alt+SysRq+H, typed on RP1's USB keyboard through `display.sock`, prints `sysrq: HELP` on the console |
| Agent on the UART | It answers on com2 at 62.8 to 63.3 s. `/chosen/vmlab,agent-uart` is `/axi/pcie@1000120000/rp1/serial@30000` |
| DHCP lease | `10.42.0.50/24` at 62.9 to 63.4 s, acknowledged to the GEM's MAC `2c:cf:67:76:6d:05` |
| Transfer up | 100 MiB in 2.8 and 2.9 s (34 to 35 MiB/s). The peer's SHA-256 equals the guest's |
| Transfer down | 100 MiB in 1.8 and 1.9 s (53 to 57 MiB/s). The guest's SHA-256 equals the peer's |
| Peer | `bad_checksums: 0`, `retransmissions: 0` |

The kernel log, read whole through the agent, has these lines:

```
macb 1f00100000.ethernet eth0: Cadence GEM rev 0x00070109 at 0x1f00100000 irq 98 (2c:cf:67:76:6d:05)
1f00030000.serial: ttyAMA1 at MMIO 0x1f00030000 (irq = 117, base_baud = 0) is a PL011 AXI
xhci-hcd xhci-hcd.0: xHCI Host Controller
xhci-hcd xhci-hcd.1: xHCI Host Controller
hid-generic 0003:0627:0001.0001: input,hidraw0: USB HID v1.11 Keyboard [QEMU QEMU USB Keyboard] on usb-xhci-hcd.0-1/input0
hid-generic 0003:0627:0001.0002: input,hidraw1: USB HID v0.01 Mouse [QEMU QEMU USB Tablet] on usb-xhci-hcd.0-2/input0
macb 1f00100000.ethernet eth0: PHY [1f00100000.ethernet-ffffffff:01] driver [Generic PHY] (irq=POLL)
macb 1f00100000.ethernet eth0: Link is Up - 1Gbps/Full - flow control off
macb 1f00100000.ethernet: gem-ptp-timer ptp clock registered.
```

No line of `macb`, `dwc3`, `xhci`, the USB buses or `ttyAMA1` says error,
fail, timeout or can't.

The two boot tests of RC14 and RC15 pass on this card's code (Ubuntu at
`53825bfc`, with its new proof): Raspberry Pi OS Lite reaches the login in
44.1 s (`d708e910`) and 40.6 s (`53825bfc`), and Ubuntu Server in 62.7 s.
At `d708e910` Ubuntu reached the login in 56.7 s and failed the old
assertion described below. Their failure scan now covers `macb`, `dwc3`, `xhci-hcd` and
`ttyAMA1` too.

RC15's expected lines `macb ... failed with error -5` and `dwc3 ... this
is not a DesignWare USB3 DRD Core` are gone. Ubuntu's console no longer
prints a `dwc3` line, because its driver now probes without an error.
Ubuntu's proof that RP1's peripherals probe is now the line of RP1's PIO,
`rp1-pio 1f00178000.pio`, which RC15 lists as expected.

## Measurements

- **Speed (the bench pin of #1205).** The aarch64 boot row: `bench/run.py
  --backend vmlab-hv --arch aarch64 --vcpus 1 --suite boot --guest
  debian-13 --repeats 3 --cpus 14-15,30-31`, on release builds, with the
  AAVMF pair of `/usr/share/AAVMF`. The before build is `55947258`
  (`next`). The after build is this card's code, given with `--hv-bin`
  (`b1402/bench.sh` on helios). The rows are not in `hv/bench/history`.
  Other users kept 2 to 7 host CPUs busy.

  | Round | Before `boot_to_agent_ready` (s, median of 3) | After | Before `boot_mips` | After |
  |---|---|---|---|---|
  | 1 (after first) | 36.17 (38.12, 36.17, 34.57) | 33.15 (33.15, 32.28, 34.89) | 505.45 | 539.81 |
  | 2 (before first) | 36.18 (36.61, 36.18, 32.17) | 42.83 (68.32, 42.83, 37.72) | 498.41 | 425.27 |
  | 3 (before first) | 40.79 (42.68, 36.61, 40.79) | 32.30 (38.25, 32.30, 32.24) | 442.03 | 562.14 |

  The repeats of both builds overlap. The fastest repeats are 32.17 s
  before and 32.24 s after, so no slowdown is seen. On `virt` the card
  changes no code path. Only the GENET's PHY moved to its own file.

  An earlier round ran while this card's `just ci::check` held the host
  (load 10 to 12). In it, one boot of the after build stopped writing to
  its serial log 245 s into the guest's time, and the round was stopped
  after 26 minutes. The before build took 45.19 s in the same conditions.
  The three rounds above ran without the check, and every boot of both
  builds reached agent ready. The stalled run is kept in `b1402/hung-run`
  on helios. Its cause is not known.
- **Boot to the login** on four vCPUs with the release build: Raspberry Pi
  OS Lite 40.6 to 44.1 s, which is within RC15's 44.6 s. The first boot
  with RV2's files reaches the login at 59 to 60 s and the agent at 63 s.

## Status of the proofs of RC16

| Proof | Status |
|---|---|
| Unit tests from RS4 | Hold in `just ci::check`: GEM 8, DWC3 2, RP1 2, the machine 1, and the stage's Pi 5 test |
| S1: a DHCP lease | Holds, to the GEM's MAC |
| S1: the transfer test | Holds: 100 MiB each way, with SHA-256 on both ends |
| S1: keys at the console | Holds: SysRq through RP1's USB |
| S1: the agent on the UART | Holds: on com2, RP1's `uart0` |

## Sources read

- RS4: the GEM chapter and register appendix of the Zynq-7000 technical
  reference manual (*from memory*), the xHCI specification, the PL011
  manual, IEEE 802.3 clause 22.
- RS7, under Q2: Linux's `drivers/net/ethernet/cadence/macb_main.c` and
  `macb.h`, and `drivers/usb/dwc3/core.c`, `core.h` and `host.c`, from the
  `rpi-6.12.y` branch. They were read for the registers that the drivers
  read and write and what they wait on. Nothing was copied.
- RS3: the `rp1` node of `bcm2712-rpi-5-b.dtb` from the pinned Raspberry
  Pi OS image (`ethernet@100000`, `usb@200000`, `usb@300000`,
  `serial@30000`, their interrupts and `dma-ranges`).

No QEMU source was read, and no file under `target/arm` (X1).

## Left for later cards

- **RC17.**
  - Snapshots of the GEM, the DWC3 globals and RP1's `uart0`. B3 still
    refuses snapshots.
  - The vmlab side of the GEM and of com2 on a Pi 5 (`board = "pi5"` in
    `src/config`).
- Ubuntu's `config.txt` adds `dtoverlay=dwc2`, which turns on the SoC's
  DWC2 at `0x1000480000`. It is tier T3, so it logs `Bad value for
  GSNPSID`. The row does not ask for it.
