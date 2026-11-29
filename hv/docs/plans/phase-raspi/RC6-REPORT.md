---
slug: phase-raspi-rc6
kind: verification
created: 2026-11-29
card: 1280
---

# RC6 of phase raspi: the GENET network device of the BCM2711

The verification report of row RC6 of `DESIGN.md`. The codes are those of
the design. Every number is *measured* on helios on 2026-11-29 unless it
says otherwise.

## What the card built

- **GENET v5** (`vmlab-hv-devices/src/nic/genet/`, RD2) at `0xfd58_0000`
  on SPIs 157 and 158: the register blocks at their offsets (`SYS`,
  `EXT`, the level-2 interrupt controllers `INTRL2_0` and `INTRL2_1`,
  `RBUF`, `TBUF`, the UniMAC, the two DMA engines, the filter block), the
  revision that Linux prints as `GENET 5.0 EPHY: 0x0000` (as the reference
  Pi 4B prints it), the 256 descriptors of each engine in the device, 17
  rings per engine with 16-bit producer and consumer indices and the
  engine's own pointer between a start and an end word address, the
  per-ring and per-engine enables and their status, the 64-byte transmit
  status block with checksum insertion (TCP and UDP, the UDP rule for a
  sum of 0), the 64-byte receive status block and the 2-byte alignment,
  the CRC forward bit, the UniMAC's promiscuous mode and its 17 match
  filter entries, the done interrupts of each ring, the MDIO controller
  with `MDIO_DONE`, and a snapshot and a reset of the device.
- **The PHY**: a clause 22 Gigabit PHY at MDIO address 1, whose link
  follows the connection to the switch and whose negotiation completes at
  once at 1000 Mb/s full duplex.
- **The Pi 4B's NIC** (`raspi.rs`): the GENET is always in the map, as on
  the board; with the machine's one NIC (`model = "genet"`, the stream
  attachment, no PCI address, no ROM, MTU 1500) it is connected to the
  switch through the `Link` that e1000 and PCnet use, else it is a port
  with no cable. A machine reset resets it.
- **S1** (`vmlab-hv-tests/tests/s1_raspi.rs`, `just raspi-net-s1`) and the
  test's TCP peer (`vmlab-hv-tests/src/tcp_peer.rs`): a DHCP server and a
  minimal TCP endpoint on the switch socket.

## Sources read

RS5 and RS7 (Q2), *from memory*: FreeBSD and NetBSD `if_genet` and
`if_genetreg.h`, Linux `bcmgenet` and `mdio-bcm-unimac`. No file was opened
in this card, and none was copied or translated. What memory did not give
was settled by the guest itself, through the S1 boot (three findings
below). RS3: the device tree `bcm2711-rpi-4-b.dtb` of the image (the
address, the two SPIs, the MDIO node at `0xe14`, the PHY at address 1,
`phy-mode = "rgmii-rxid"`, the `dma-ranges` of `scb`, which map bus
addresses 1:1 onto RAM). IEEE 802.3 clause 22 for the PHY. The reference
Pi 4B's `dmesg` (operator PQ5) for the revision line. No QEMU source was
read; QEMU has no GENET (RM2). No file under `target/arm` was read (X1).

## The proofs of the row

### Unit tests from RS5

`nic/genet/tests.rs`, 12 tests, drive the model the way the drivers do:
the identity, the MAC registers, the masks and the status of the engines
at reset; the PHY on MDIO address 1 (identifier, read failure at another
address, `MDIO_DONE` on the line of `INTRL2_0`, the link following the
switch, negotiation restart, reset, power-down); a frame in three
fragments sent without its status block and with its UDP checksum
inserted and verified over the pseudo-header; a frame without the
checksum request sent as it is; the transmit ring wrapping after 128
descriptors and a priority ring raising `INTRL2_1`; nothing sent while the
MAC is in reset, and descriptors waiting while the engine is off; a
received frame after its status block and the alignment, a padded short
frame, a broadcast, the CRC forwarded; a full receive ring holding the
frame until the consumer frees a buffer, the engine's pointer wrapping and
the 16-bit index wrapping; the filters (station, broadcast and multicast
with no entry enabled, Linux's entries, promiscuous, the receiver off); a
frame too long for its buffer counted as a discard; a snapshot that keeps
the rings, quiesce, and a reset; and receive ring 0 taking frames when ring
16 is off, raising `INTRL2_1` bit 16. `raspi/tests.rs` adds a guest
program that reads the revision, the station address and an MDIO
transaction from the machine with no NIC, and the validation of the
machine's NIC (one GENET, no PCI address, the stream attachment).

### S1: a DHCP lease and 100 MiB each way

`just raspi-net-s1` (hv/) takes the inputs of RC2's S1 (Raspberry Pi OS
Lite 64-bit `2026-10-06-raspios-trixie-arm64-lite`, its `kernel8.img`, the
tree that QEMU's `raspi4b` hands that kernel) and puts back the GENET node,
which QEMU removes because it has no GENET, with the values of the image's
own tree and the `local-mac-address` that the firmware writes (RF5)
(`scripts/raspi-net-inputs.sh`). The test boots the Pi 4B with 4 vCPUs and
2 GiB from the card (a qcow2 overlay), with one GENET NIC on a switch
socket that the test hosts. The guest's own NetworkManager asks for the
lease. At a root shell on the PL011 (`systemd.debug_shell`) bash's
`/dev/tcp` sends 100 MiB from `/dev/urandom` to the peer's sink, and reads
100 MiB of the peer's source into `sha256sum`.

Result (release build of commit `95628585`, run on 2026-11-29; the later commits change formatting, tests and documents only):
1 passed in 74.8 s.

| Step | Measured |
|---|---|
| The root shell | 15.8 s after the start |
| The lease (`10.42.0.50/24` on `eth0`, acknowledged to `dc:a6:32:76:6d:01`) | 59.5 s after the start |
| Up, guest to host | 104,857,600 bytes in 7.3 s (13.8 MiB/s); SHA-256 `d28b89fb…da750f64d` on both ends |
| Down, host to guest | 104,857,600 bytes in 3.7 s (26.8 MiB/s); SHA-256 `e8b77f00…e571789a` on both ends |
| Segments with a wrong IPv4 or TCP checksum | 0 (the TCP checksums of the upload were inserted by the model) |
| Retransmissions of the peer | 0 |
| `ip -s link show eth0` | RX 113,075,730 bytes, 144,159 packets, 0 errors, 0 dropped; TX 108,997,285 bytes, 76,589 packets, 0 errors |

The kernel log: `bcmgenet fd580000.ethernet: GENET 5.0 EPHY: 0x0000`,
`unimac-mdio unimac-mdio.-19: Broadcom UniMAC MDIO bus`, `bcmgenet
fd580000.ethernet: configuring instance for external RGMII (RX delay)`,
`bcmgenet fd580000.ethernet eth0: Link is Up - 1Gbps/Full - flow control
off`. The first two lines are those of the reference Pi 4B.

## Findings

Three things that memory of the drivers got wrong, each found with the
debug shell on the S1 boot and fixed in the model or in the inputs:

1. **Linux 6.12 waits for every ring to report itself off.** Before it
   sets the rings up, `bcmgenet` waits for `DMA_STATUS` to have bit 0 (the
   engine) and bit `n + 1` for each of its rings; with bit 0 alone `ip link
   set eth0 up` failed with `failed to halt Tx DMA` and `ETIMEDOUT`. The
   status now reports each disabled ring.
2. **Linux 6.12 uses ring 0, not ring 16.** It enables receive ring 0 alone
   (`DMA_CTRL` `0x3`, `DMA_RING_CFG` `0x1`) and transmit rings 0 to 4. A
   received frame now goes to ring 16 when ring 16 is enabled, else to the
   lowest enabled ring, and raises `INTRL2_1` bit `16 + n` for it. The
   BSD drivers use ring 16.
3. **systemd-firstboot holds the boot of the image.** Its wizard waits for
   an answer on the console and holds `sysinit.target`, so NetworkManager
   never starts. The S1 command line masks `systemd-firstboot.service`, as
   RC2's masks `userconfig.service`; RV2 (RC8) answers both with the
   first-boot files.

The model logs what happens to received frames when it changes (put into a
ring, held for a buffer, dropped and why), which is how finding 2 was seen.

## Differences from the board

- The PHY's identifier (`0x766d6c01`) matches no Linux PHY driver, so the
  guest binds its generic PHY driver. The board's BCM54213PE has vendor
  registers for its delays and LEDs that a guest does not need for a link.
- The receive checksum word of the status block is 0: the guest checks
  every checksum itself (`CHECKSUM_NONE`).
- No wake-on-LAN, pause frames, loopback, steering by the filter block, or
  statistics counters (they read 0).
- The station address registers start with the machine's MAC, as the
  board's firmware leaves them.

## Measurements

- **Speed (the bench pin of #1205).** The aarch64 boot row (`bench/run.py
  --backend vmlab-hv --arch aarch64 --vcpus 1 --suite boot --guest
  debian-13 --repeats 3 --cpus 14-15,30-31`, release build, governor
  `performance`, the AAVMF pair of RC2), before on `2f066f48` (`next`) and
  after on `da9c7f6e` (this card's code), one after the other on helios.
  The four rows are in `hv/bench/history/aarch64.jsonl`; the after rows say
  `dirty` because that commit lacked the lock entry of `sha2` for the test
  crate, which the build added (the binary is the same).

  | Workload | Before | After |
  |---|---|---|
  | `boot_to_agent_ready` (s, median of 3) | 40.91 (47.14, 40.91, 36.23) | 34.31 (34.31, 52.28, 33.94) |
  | `boot_mips` (median of 3) | 457.08 | 521.29 |

  Host load: the load average was 22.5 at the start of the before row and
  9.6 at the start of the after row (32 CPUs), with other cards' builds
  and VMs running. The difference is that noise: the `virt` path has no
  change of this card (one variant of `NicModel`, which `virt` refuses as
  it refuses every non-virtio model, and one refusal on pc).
- **The S1 transfer** (above): 13.8 MiB/s up and 26.8 MiB/s down through
  the GENET on the emulator, four vCPUs.

## Shared interfaces changed

- `vmlab-hv-proto`: `NicModel::Genet` (serialised `"genet"`), one variant.
  The pc machine refuses it by name, q35 and `virt` refuse every
  non-virtio model already.
- `vmlab-hv-vmm`: `builder::parse_nic_mac` is `pub(crate)` for `raspi.rs`.
- `vmlab-hv-tests`: the DHCP helpers of `switch.rs` are `pub(crate)` for
  the TCP peer, and the crate depends on `sha2` (a workspace dependency).

## Status of the proofs of RC6

| Proof | Status |
|---|---|
| Unit tests from RS5 | Hold: 12 device tests and 2 machine tests in `just ci::check`. |
| S1: a DHCP lease and a 100 MiB transfer with a checksum in both directions | Holds (`just raspi-net-s1`, outside `just ci::check`: its inputs are fetched). |
| Speed before and after (#1205) | The aarch64 boot row does not move beyond the noise of the host: 40.91 s before, 34.31 s after. |

## Left for later cards

RC3 writes `local-mac-address` into the tree from the firmware stage
(RF5) and puts the node back for the guest's own tree. RC7 snapshots the
machine with the GENET (the device already saves and restores its state).
RC8 makes `describe.rs` set `NicModel::Genet` for a Pi's interface. Typing
a whole command line at once into the PL011's socket loses characters; the
test types four bytes at a time (the PL011's receive path, outside this
card).
