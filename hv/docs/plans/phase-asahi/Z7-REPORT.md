---
slug: phase-asahi-z7
kind: verification
created: 2026-11-30
card: 1390
---

# Z7 of phase asahi: virtio-mmio beside the Apple devices

The verification report of row Z7 of `DESIGN.md`. The codes are those of
the design. Every number is *measured* on helios on 2026-11-30, at the
commit of the branch `card-1390` that each section names.

## Q3

The design recommends no to Q3 and says that Z7 is built "only by the
answer to Q3". The leader of the board made the card and gave it out, so
this card takes Q3 as answered yes, in the form of the design's option: a
tool for the tests of later cards. Nothing of the faithful paths (K1 to
K8) changes, and K9 is left out of the ADT of a machine whose description
names no disk and no NIC.

## What the card built

- **The virtio-mmio transport.** `vmlab-hv-devices/src/virtio/mmio.rs`:
  VIRTIO 1.2 §4.2, version 2 only, around any `VirtioDevice`. It accepts
  FEATURES_OK only with `VIRTIO_F_VERSION_1`, keeps the queue registers of
  a ready queue, has no shared memory region, and drives one level
  interrupt line that is high while InterruptStatus has a bit. Status 0
  and a reset of the machine return it to power-on, and an interrupt of
  the device from an earlier activation raises nothing. The `virt`
  machine's virtio-mmio slots answer as empty slots and had no transport
  behind them: the design's "the transport exists in `virt`" (K9) was not
  exact, and the transport is new work of this card.
- **K9 on the machine (N26).** `vmlab-hv-vmm/src/apple.rs`: the disks of
  the description and then its NICs, each on a transport at
  `0x7_0000_0000 + 0x4000 * n` with AIC IRQ `880 + n` (vmlab-hv's own
  values, above every address and interrupt of `t8103.dtsi`), at most 16
  together because m1n1 copies `virtio0` to `virtio15`. A disk is a
  virtio-blk disk on a raw or qcow2 image, served by the queue worker as
  on `virt`; a NIC is virtio-net on a switch socket (`stream` or
  `stream_vnet`). Every other disk or NIC is refused by name: the NVMe disk
  of the real machine is K5, and TAP queues need the binary's network
  registry. The ADT names each transport as `/arm-io/virtioN` with its
  `reg` and one interrupt word, as m1n1's `dt_transfer_virtios` reads
  them (M6). A reset of the machine resets each transport and its device.
- **No snapshot.** The machine registers no disk for snapshots, so a
  snapshot of it is refused as before (Z5 brings them).
- **P7.** `scripts/asahi-linux.sh <dir> <m1n1> z7` merges
  `tests/asahi/linux-z7.config` over the configuration of Z2 (virtio-mmio,
  virtio-blk, virtio-net, ext4, and the network stack of udhcpc and ping),
  appends no initramfs, and makes `root.img`, a 32 MiB ext4 image with
  busybox, the init of the card (`tests/asahi/init-z7`) and a udhcpc
  script, with `mke2fs -d` and no root. `just asahi-z7` in `hv/` builds
  m1n1 v1.9.9 (the Makefile's default is a development build, which keeps
  `dt_transfer_virtios`), the kernel and the image, and runs the seam.

## The proof of the row

### Unit tests

`cargo test -p vmlab-hv-devices --lib virtio::mmio`: 8 passed (the
identity registers and 4-byte accesses, the device configuration at
0x100, the feature negotiation, a read request with the line raised until
acknowledged, a ready queue's registers, QueueNum, Status 0 and a machine
reset, and a handle of an earlier activation).
`cargo test -p vmlab-hv-vmm --lib apple`: 15 passed, of which 3 are new
(the checks of disks and NICs, the ADT of Z7, and the transport placed on
the bus and reset with the machine).

### Seam: Linux mounts a root from virtio-blk and gets a lease on virtio-net

`linux_mounts_its_root_from_virtio_blk_and_gets_a_lease_on_virtio_net`
(`s1_apple.rs`), a release build of vmlab-hv at commit `99bc5d86`, through
`just asahi-z7`, 1 vCPU, a copy of `root.img` as the disk and the test
switch of `vmlab-hv-tests` (`MiniSwitch`, with its DHCP server and its
gateway) on the NIC's socket:

```
FDT: Adding virtio0 found in ADT
FDT: Adding virtio1 found in ADT
[    1.363759] virtio_blk virtio1: 1/0/0 default/read/poll queues
[    1.372112] virtio_blk virtio1: [vda] 65536 512-byte logical blocks (33.6 MB/32.0 MiB)
[    1.492952] EXT4-fs (vda): mounted filesystem 44104f1e-... r/w with ordered data mode. Quota mode: disabled.
[    1.494665] VFS: Mounted root (ext4 filesystem) on device 254:0.
asahi z7: / is /dev/root ext4 rw
asahi z7: the root file system of card Z7
udhcpc: lease of 10.42.0.50 obtained from 10.42.0.1, lease time 3600
asahi z7: eth0 has 10.42.0.50 from 10.42.0.1
2 packets transmitted, 2 packets received, 0% packet loss
 51:         57      AIC 66416 Level     virtio1
 52:         13      AIC 66417 Level     virtio0
```

The shell of the root on the disk came 2.4 s after the start. The switch
saw the DISCOVER, the REQUEST and its own ACK, and frames from the NIC's
MAC; the gateway answered both pings; and both transports took their AIC
interrupts (880 and 881, which Linux shows with the AIC's type in the
high half). Result: 1 passed, 0 failed.

The only access that no device decoded was the read of `0x2_3520_8004`
that Z2 names (the second serial port, N27). m1n1 printed the same missing
nodes as in Z1 and Z2.

## Findings

- **F1. The order of the virtio devices in Linux is not the ADT's.** m1n1
  adds each `virtio@` node at the start of the root's children (libfdt's
  `fdt_add_subnode`), so Linux probes `virtio1` of the ADT first: the disk
  of slot 0 is Linux's `virtio1`, the NIC its `virtio0`. A guest finds the
  disk by its name (`vda`) and the NIC by its MAC, not by the index.
- **F2. The transport did not exist.** See "What the card built": the
  size S of K9 holds for the machine's part; the transport was about 450
  lines with its tests.

## U6: distribution kernels and virtio-mmio

The kernel of Asahi's Arch Linux ARM packages (`AsahiLinux/PKGBUILDs`,
`linux-asahi/config` at `382f65b3`, Linux 7.2.12) has
`CONFIG_VIRTIO_MMIO=m`, `CONFIG_VIRTIO_BLK=y` and `CONFIG_VIRTIO_NET=m`.
So that kernel can use K9, with the virtio-mmio and virtio-net modules in
its initramfs; a root on the disk then needs no module of its own besides
`virtio_mmio`. The Fedora Asahi Remix kernel was not checked: U6 is
settled for one distribution kernel, and Z14 checks the image it picks.

## Speed (the bench pin of #1205)

The card changes no path of `virt` and nothing that the aarch64 boot row
of the bench runs (`debian-13` on `virt`): the transport is new, and the
Apple machine places it only for a description with disks or NICs. So the
check is on the Apple machine itself, pinned to the bench's CPUs
(`taskset -c 14-15,30-31`): the time from the start of vmlab-hv to Z2's
initramfs shell at 1 vCPU, release builds of `next` at `45221e40` (the
base of this card) and of this card at `99bc5d86`, alternating, five
rounds, on helios at a load average of 8 to 13 (other cards' work), by a
script under `b1390` on helios that is not committed:

| Build | Z2's shell (s) | Median |
|---|---|---|
| base | 2.09, 2.09, 2.09, 2.09, 2.10 | 2.09 |
| branch | 2.11, 2.09, 2.11, 2.11, 2.16 | 2.11 |

The two are the same within the noise. Z7's boot to the shell of the root
on virtio-blk, with the same pin and the card's build: 2.39, 2.33 and
2.32 s.

## Shared interfaces changed

- `vmlab-hv-devices`: the new module `virtio::mmio` (`VirtioMmio`,
  `SIZE`, `VENDOR`).
- `vmlab-hv-vmm`: `apple::map::VIRTIO`, `VIRTIO_STRIDE`, `VIRTIO_COUNT`,
  `VIRTIO_IRQ` and `apple::virtio_slot`; an Apple description may name
  disks and NICs.
- `scripts/asahi-linux.sh` takes a third argument, the stage (`g1` by
  default).

## Open

- No snapshot of the machine with its virtio devices (Z5).
- TAP NICs on the Apple machine: they need the network registry of the
  binary's device set, which the Apple build does not take.
- U-Boot does not see the disk (M7): the kernel is an m1n1 payload.

## Sources read

The VIRTIO 1.2 specification, §2 and §4.2. W2, m1n1 v1.9.9 (MIT):
`src/kboot.c` (`dt_transfer_virtios` and where it is called) and the
`Makefile` (`RELEASE`). W4, Linux v6.18: `t8103.dtsi`, `t8103-jxxx.dtsi`,
`t8103-j274.dts` and `t8103-pmgr.dtsi`, for the addresses and the
interrupts in use. The kernel configuration of `AsahiLinux/PKGBUILDs` for
U6. Read for facts, nothing copied. No Apple file, no Apple device tree,
and no QEMU source.
