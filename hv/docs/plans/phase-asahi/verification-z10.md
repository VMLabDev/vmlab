---
slug: phase-asahi-z10
kind: verification
created: 2026-11-29
card: 1292
---

# Verification of card Z10: an NVMe core model

This is the report of the proof of row Z10 of `DESIGN.md`: the part of N12
that is standard NVMe, on `DiskImage`, as a PCI function on `virt`, with
QEMU's `nvme` device as the oracle through qtest. Every run was on helios
(QEMU 11.1.3) on 2026-11-29.

## Sources

W8 only: the NVM Express Base Specification 1.4, the PCI Local Bus
Specification 3.0 and the PCI Express Base Specification 4.0. QEMU ran as a
program. No QEMU source, no Apple file, no m1n1 or Asahi driver source was
read for this card. The CPU core is not touched (`3d:X1` holds).

## What was built

- `vmlab-hv-devices/src/nvme/mod.rs`: an NVMe 1.4 controller as a PCI
  function. Configuration space with MSI-X (65 vectors, table and PBA in
  BAR0), power management and a PCI Express capability. BAR0 of 16 KiB:
  CAP, VS, INTMS and INTMC, CC, CSTS, AQA, ASQ, ACQ and the doorbells.
  One namespace of 512-byte blocks on a `DiskImage`, 64 I/O queue pairs,
  PRPs with lists, INTx and MSI-X. Admin commands: create and delete I/O
  queues, identify (CNS 0, 1, 2, 3, 5, 6, 7, 8, 13h, 1Ch), get and set
  features, get log page (error, SMART, firmware slots, effects), abort,
  asynchronous event request. NVM commands: flush, read, write, write
  zeroes, dataset management. Snapshot (`NVM1`) and reset. A doorbell write
  runs the commands it makes visible before it returns, so a saved state
  holds no command in flight.
- `DiskBus::Nvme` in the machine description (`vmlab-hv-proto`): one
  controller per disk on `virt`, the disk's `id` as its serial number. q35
  refuses it. Z11 adds the Apple front as a further value.
- `scripts/virt-nvme-oracle.py` and `docs/hwref/virt-nvme-oracle.json`:
  the recorded qtest run.

Mark: E. The guests that exercise it are AAVMF (NvmExpressDxe) and Linux
6.12 (`nvme`), below.

## The register oracle

`python3 hv/scripts/virt-nvme-oracle.py --output ...` runs
`qemu-system-aarch64 -machine virt,accel=qtest,highmem=off` with
`-device nvme,serial=vmlab-nvme-0` on a 4 MiB raw image and records 799
steps: every configuration-space dword at power-on, BAR sizing, the write
masks of the header and the capabilities, every controller register at
power-on and its write mask, enable, 105 commands with their completion
entries and the bytes they wrote, the INTx level after each step, MSI-X
messages pointed at RAM, a masked vector and the function mask with the
PBA, queue creation and deletion errors, a completion queue that wraps,
shutdown, disable and enable again.

`nvme::tests::the_model_matches_qemu_nvme_on_virt_through_qtest` replays
the steps on the model and compares every read, every completion entry,
every byte of guest memory the controller wrote, and INTx. It passed with
more than 2,000 values compared.

What the model presents differently, on purpose, each named in the test
with its reason:

| Field | QEMU | Model | Reason |
|---|---|---|---|
| Identify controller FR | `11.1.3` | `1.0` | QEMU reports its own version |
| OACS | 012Bh | 0 | No format, namespace management, directives or doorbell buffer |
| ONCS | 075Dh | 000Ch | Dataset management and write zeroes only |
| OCFS, SGLS | copy formats, SGLs | 0 | No copy command, PRPs only |
| NSFEAT bit 2 | 1 | 0 | No deallocated-block error |
| DLFEAT | 9 | 0 | A deallocation is a hint to the image |
| Effects log | QEMU's commands | the model's commands | Where both list a command, the effects agree |
| Identify CNS 1Ch | NVM and zoned | NVM | No zoned command set |
| Identify CNS 1Fh, NSID 0 | Invalid Namespace | Invalid Field | An unknown CNS |
| Two commands in one doorbell write | completed in the order the reads ended | in submission order | Both are allowed |

The intercepted inputs of the GIC showed no INTx change on QEMU 11.1.3,
so the script reads the interrupt status bit of the PCI status register,
which is the level the function drives. INTx after a submission doorbell
is not compared: QEMU runs commands on its main loop, the model inside the
write.

Below the oracle, unit tests cover a full completion queue that holds
commands back, a read-only namespace, a snapshot with an unconsumed
completion restored on a new controller, and reset.

## The seam

- **S1, in `just ci::check`.**
  `vmlab-hv-tests/tests/virt_devices.rs`,
  `a_virt_guest_reads_and_writes_an_nvme_disk`: a guest program on the
  emulated `virt` machine finds the function on the PCI host, places BAR0,
  enables the controller, identifies it and namespace 1, creates an I/O
  queue pair, reads two blocks of the image, writes 12 KiB over a PRP list,
  flushes and reads past the end (LBA Out of Range). After the machine quits
  the host finds the write in the image file.
- **Debian on `virt` boots from it.** The bench's boot suite with the
  template overlay on `bus = "nvme"` in place of virtio-blk (a wrapper that
  changes only the disk of `backends.hv_machine_description` and writes no
  history): `debian-13@13.20261001.0`, 2 vCPUs, the release `vmlab-hv` of
  this branch, AAVMF from `/usr/share/AAVMF`.

  ```
  BdsDxe: starting Boot0002 "UEFI QEMU NVMe Ctrl debian-nvme 1" from PciRoot(0x0)/Pci(0x1,0x0)/NVMe(0x1,00-00-00-00-00-00-00-00)
  Loading Linux 6.12.111+deb13-cloud-arm64 ...
  agent ready after 70.63s
  probe: findmnt -no SOURCE /      -> /dev/nvme0n1p1
         lsblk -dno NAME,SIZE,MODEL -> nvme0n1 20G QEMU NVMe Ctrl
  [    1.850766] nvme nvme0: 2/0/0 default/read/poll queues
  [    1.868230] nvme nvme0: Ignoring bogus Namespace Identifiers
  [   20.596130] EXT4-fs (nvme0n1p1): re-mounted 3d11ed6b-... r/w.
  ```

  The namespace identifier line is Linux's quirk for the PCI ID 1b36:0010,
  which it prints for QEMU's device too. This boot is not in a gate: it
  needs the template and minutes of emulation.

## Open

- Commands run on the vCPU that rings the doorbell, flushes included. A
  worker thread, as the AHCI has, is left to the card that needs it.
- No SGLs, no shadow doorbells, no format or namespace management.
