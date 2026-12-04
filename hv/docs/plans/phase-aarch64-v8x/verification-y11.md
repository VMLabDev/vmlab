---
slug: phase-aarch64-v8x-y11
kind: verification
created: 2026-11-29
card: 1253
---

# Verification of card Y11: the ITS

This is the report of the proof of row Y11 of `DESIGN.md`: V7, the ITS,
LPIs, the IORT and `msi-map`. Every run was on helios (QEMU 11.1.3) on
2026-11-29.

## What was built

- **The ITS** (`vmlab-hv-devices/src/gicv3_its.rs`): the command queue
  (`GITS_CBASER`, `GITS_CWRITER`, `GITS_CREADR`), the device and collection
  tables of `GITS_BASER0` and `GITS_BASER1`, flat or two-level, in pages of
  4, 16 or 64 KiB, the interrupt translation tables, the commands `MAPD`,
  `MAPC`, `MAPTI`, `MAPI`, `MOVI`, `DISCARD`, `INT`, `CLEAR`, `INV`,
  `INVALL`, `MOVALL` and `SYNC`, and `GITS_TRANSLATER`. The reset values and
  the write masks of the registers are QEMU's, read over qtest
  (`GITS_TYPER` 0x1f_0001_efb1, an ITT entry of 12 bytes, 16 DeviceID,
  EventID and collection ID bits). The format of each table entry is the
  model's own, as the specification leaves it to the implementation. The
  header of the file lists the choices. Snapshot section `gicv3-its`
  (`GITS\x01`).
- **LPIs** (`gicv3.rs`): each redistributor keeps its pending LPIs and reads
  the configuration byte of each from the table of `GICR_PROPBASER` when it
  chooses its candidate, so `INV` and `INVALL` only ask for that choice
  again. The pending table is read when `EnableLPIs` turns on without
  `PTZ`, and written when it turns off. An acknowledge takes an LPI's
  pending state, and its end of interrupt drops the running priority only.
  The pending LPIs are part of the `GIC3\x01` state, a field that an older
  state reads as empty.
- **MSIs of the PCI functions** (`virt.rs`): each function on bus 0 has a
  sink of its own that sends its message to `GITS_TRANSLATER` with its
  requester ID as the DeviceID.
- **The firmware tables**: the device tree node `its@8080000`
  (`arm,gic-v3-its`, `msi-controller`, `#msi-cells`) under the GIC, and
  `msi-map = <0 &its 0 0x10000>` on the PCI host; the GIC ITS structure of
  the MADT; the IORT with an ITS group node and a root complex node that
  maps requester IDs 0 to 0xffff to the same DeviceIDs of that group.
- **Which shape a machine gets** (`vmlab-hv-proto`): `"gic": "v3"` is now
  QEMU's `gic-version=3`, the GICv3 with its ITS, and a `virt` machine of
  more than 8 vCPUs gets it by default. The INTx shape of Y10 stays as
  `"gic": "v3-noits"` (QEMU's `its=off`), which the boot lockstep of
  `a64_boot_lockstep.rs` now asks for, since its leader runs `its=off`.
  A snapshot of a machine with the ITS holds the section `gicv3-its`, and
  a restore into the other shape refuses for the missing or the extra
  section.

## The proof

### The `its` tests of kvm-unit-tests

`scripts/a64-kvm-unit-tests.py --its --max-smp N` (new flag) at commit
`4e8011ea`, release build: QEMU `-machine virt,gic-version=3 -cpu
cortex-a53` against a machine description with `"gic": "v3"`. The tests are
those of `--gicv3` and the two `its` tests that do not migrate,
`its-introspection` and `its-trigger`. The three migration cases were
verified separately below.

| `--max-smp` | Same result lines as QEMU | Differ |
|---|---|---|
| 4 | 6 of 6 | none |
| 16 | 6 of 6 | none |
| 32 | 5 of 6 | `psci`: QEMU fails `psci: cpu-on`, vmlab-hv passes it (as at Y10) |

On both sides `its-introspection` passes its 5 subtests and `its-trigger`
its 6: an `INT` reaches the CPU of its collection, a disabled LPI does not
fire and fires after `INVALL`, and an unmapped device makes no LPI.

### The hwref diff for `gic-version=3`

`scripts/hwref/virt_fwcfg.py` captured three more configurations with
`-machine gic-version=3`: `gicv3-its-smp4-2g`, `gicv3-its-smp16-4g` and
`gicv3-its-smp32-4g` (`docs/hwref/virt-fwcfg/`). `tests/virt_hwref.rs`
generates every fw_cfg file of each, byte for byte, and the product tables
differ only inside the allow-list (V5: no PMU). No rule was added. QEMU's
tables differ from those of `its=off` in two places only: the ITS structure
of the MADT, and the IORT (an ITS group node of revision 1 with ITS ID 0,
and a root complex node with identifier 1 and one ID mapping).
`loader_program_yields_tables_a_guest_can_walk` walks the tables at 1, 16
and 32 CPUs with the ITS too.

### The four templates at 16 vCPUs, with ITS interrupts (R4)

`bench/run.py --backend vmlab-hv --arch aarch64 --vcpus 16 --suite boot
--repeats 1 --gic v3 --cpus 0-31 --probe <...>` (the new flags) at the
release build of `4e8011ea`, AAVMF of `/usr/share/AAVMF`. The probe reads
`dmesg`, `/proc/interrupts`, then 128 MiB from `/dev/vda` with
`iflag=direct` in 4 KiB blocks, then `/proc/interrupts` again.

| Template | Agent ready | ITS interrupt lines in `/proc/interrupts` | Interrupts on them at agent ready, and after the read | 128 MiB direct read |
|---|---|---|---|---|
| debian-13 | 32.46 s | 19 | 2,230, 35,295 | 6.73 s |
| ubuntu-24.04 | 40.32 s | 19 | 3,028, 37,056 | 10.52 s |
| fedora-44 | 76.41 s | 19 | 1,220, 34,036 | 8.14 s |
| alpine-3.23 | 72.32 s | 19 | 2,416, 35,225 | 6.30 s |

Helios had a load average of 9 to 15 from other cards, so the times are
no measurement. In each guest the 19 lines are `ITS-PCI-MSIX` (Ubuntu's
kernel names them `ITS-MSI`): the configuration vector and 16 request
queues of virtio-blk, each queue's interrupts on its own CPU, and the two
vectors of virtio-serial. No PCI function is on an INTx line. Ubuntu's
`dmesg` says `PCI/MSI: ITS@0x8080000 domain created`, and each guest
`GICv3: CPUn: using allocated LPI pending table`.

### Unit tests

`gicv3_its_tests.rs` (12 tests): the reset values and write masks against
QEMU's; `INT` to the CPU of a collection, once, and the running priority
after its end; a message of a function translated by its DeviceID, and
nothing for another address, event or device; a CPU's write of
`GITS_TRANSLATER`; a disabled LPI pending until `INVALL`; an SPI of a
higher priority before an LPI; `CLEAR`, `DISCARD` and an unmapped device;
`MOVI` and `MOVALL`; a two-level device table; commands waiting while the
ITS is disabled; the pending table on `EnableLPIs`; snapshot, reset and
refusal of a bad state. In `vmlab-hv-vmm`: the ITS node and `msi-map` of
the tree, the validation of `v3-noits`, and the snapshot test of a GICv3
machine in both shapes.

## Speed

The card asks for the speed before and after with the pin of #1205, and
for the fastpath rows of the net bench against the INTx shape.

**The GICv2 path.** A machine of up to 8 vCPUs keeps its GICv2, its v2m
frame and its one MSI sink: nothing of this card is on that path but the
match on the controller at assembly. `bench/run.py --backend vmlab-hv
--arch aarch64 --vcpus 4 --repeats 3 --suite boot --guest debian-13` with
the pin of #1205 (no `--cpus`), the `next` base (`ca55cc54`) and this
branch (`4e8011ea`) in turn, twice each, on 2026-11-29 between 06:10 and
06:17, load average 6 to 11:

| Build | Boot to agent ready (s) | Median |
|---|---|---|
| base | 30.55, 28.19, 29.14, 26.90, 30.43, 30.26 | 29.70 |
| branch | 28.25, 28.30, 26.78, 28.43, 38.90, 26.46 | 28.28 |

The branch is not slower. The 5 % between the medians is inside the
spread of either build.

**The ITS against the INTx shape.** The net bench has no aarch64 rows: the
TCG machine of `bench/run.py` has no NIC (`"nics": []`), and the
`fastpath` scenario of e2e is of the x86 KVM path. So there are no
fastpath rows to take, and the interrupt path was measured on the disk
instead: debian-13 at 16 vCPUs (`--cpus 0-31`), `"gic": "v3"` and
`"gic": "v3-noits"` in turn, three times each, a 128 MiB read of
`/dev/vda` with `iflag=direct` in 4 KiB blocks (32,768 requests, one
interrupt each), between 06:16 and 06:21:

| Shape | Boot to agent ready (s) | The read (s) | Median of the read |
|---|---|---|---|
| ITS (`v3`) | 29.18, 32.28, 30.57 | 5.97, 5.83, 6.32 | 5.97 |
| INTx (`v3-noits`) | 29.97, 28.18, 57.30 | 6.38, 6.14, 7.77 | 6.38 |

The ITS shape read 6 % faster by the medians. The guest saw 19 ITS lines
with `v3` and none with `v3-noits`. One `dd` keeps one request in flight
on one queue, so this load does not reach what V7 names as the slow case of
INTx: many queues of one device sharing a level line. The last INTx boot
(57.30 s) ran while the load average rose to 14. A net bench of the
aarch64 TCG machine, with multiqueue virtio-net, is what would measure V7's
case; it does not exist yet.

## Open

- Closed by #1597. On helios at four vCPUs, pinned kvm-unit-tests
  `32f8ad45` passed all three cases through vmlab-hv snapshot and restore
  (3 cases, 6 guest assertions). At the guest's migration prompt, the
  runner pauses and saves to a writable qcow2 disk, waits for the source
  process to exit, loads the snapshot into a fresh paused process, then
  sends the continuation byte through the PL011 and resumes.

  | Case | Verified after restore |
  |---|---|
  | `its-migration` | LPI 8195 reaches CPU 3 and LPI 8196 reaches CPU 2. |
  | `its-pending-migration` | Both target CPUs handle 128 LPIs each. |
  | `its-migrate-unmapped-collection` | The existing mapping still works, LPI 8192 retains its configuration, and the restored translation delivers LPI 8192 once its collection is mapped. |

  Run just these cases with
  `python3 hv/scripts/a64-kvm-unit-tests.py --work /path/to/work --vmlab-hv /path/to/vmlab-hv --its its-migration its-pending-migration its-migrate-unmapped-collection`.
  The runner enables the pinned suite's `ERRATA_8c58be34494b` gate for the
  unmapped collection test so the guest exercises it.
- The ITS caches nothing: each message reads the device table entry, the
  ITT entry and the collection table entry from guest memory.
- V4 is still open: one lock for the controller, which the ITS takes after
  its own.
