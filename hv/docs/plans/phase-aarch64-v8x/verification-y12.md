---
slug: phase-aarch64-v8x-y12
kind: verification
created: 2026-11-29
card: 1329
---

# Verification of card Y12: more than 8 vCPUs for an aarch64 VM

This is the report of the proof of row Y12 of `DESIGN.md`: V8 and V9 on
the vmlab side, and V13. Every run was on helios on 2026-11-29, at commit
`8d293017` unless the row says another.

## What was built

- **The limit** (`src/config/hypervisor.rs`): an aarch64 VM on vmlab-hv
  takes 1 to 32 vCPUs, where it took 1 to 8. `virt_gic` gives the
  controller of a vCPU count (V8, Q5): the GICv2 up to 8, the GICv3 with
  its ITS above. `virt_max_vcpus` gives the limit of a controller (V9): 8
  for the GICv2, 32 for the GICv3, the recommended answer to Q6. 33 or
  more is refused by name, as 9 was.
- **The machine description** (`src/labd/hypervisor/vmlab_hv/describe.rs`):
  `gic` is `"v3"` above 8 vCPUs. Up to 8 the field stays absent, which
  vmlab-hv reads as the GICv2, so the description of an existing machine
  is byte for byte what it was. That matters: an online snapshot is
  restored against the SHA-256 of the description (`machine_digest`), so
  writing `"gic": "v2"` would orphan every online snapshot of an existing
  aarch64 VM although its guest sees the same controller (HV-D30). The
  first version of this card did write it; the review found it (F1).
- **The PRD** (§22.5) and the manual (`guide/host.wcl`) say 1 to 32 vCPUs,
  the controller of each range, and the refusal above 32.
- **e2e** (`e2e/labs/admin-lab`, `scenarios/admin.py`): `arch.emulated`
  starts a second VM, `arm16`, with 16 vCPUs on a vmlab run, reads
  `"gic": "v3"` in its description and waits for AAVMF on its serial
  console. It finds no `gic` key in that of `arm01`. A QEMU run starts
  `arm01` alone, as QEMU's `virt` argv has the GICv2.

## The proof

### `just ci::check`

`stc check card-1329` at `8d293017`: exit 0. The new tests:
`an_aarch64_vm_gets_its_gic_from_its_vcpu_count` (1, 8, 9, 16 and 32
vCPUs) and `an_aarch64_vm_is_refused_only_what_virt_lacks` (9, 16 and 32
accepted, 33 refused naming the GICv3).

### e2e `arch.emulated` with a 16-vCPU machine

The e2e image of commit `ec58f0a1`, after the fix of F1 (`just e2e::image-build`, tagged
`vmlab-e2e-b1329`), and in it `scenarios.admin.emulated_aarch64` alone,
started by a driver as `run.py` starts a scenario (the full `admin`
scenario also builds the x86 base template, which this row does not
need): `arch.emulated` **pass**. `vmlab up` started `arm01` and `arm16`
on vmlab-hv and no QEMU, `arm01`'s description had `"vcpus": 1` and
no `gic` key, `arm16`'s `"vcpus": 16` and `"gic": "v3"`, AAVMF printed
`UEFI` on the serial console of each, and the screenshot of `arm01` was a
PNG.

### The stress rows of V13

`bench/run.py --backend vmlab-hv --arch aarch64 --vcpus 8,16 --repeats 2
--suite full --guest debian-13 --cpus 0-31`, a release build of
`vmlab-hv`, AAVMF of `/usr/share/AAVMF`, load average 7 to 18 from other
work. The 16-vCPU machine gets the GICv3 with its ITS by its count. Rows
in `hv/bench/history/aarch64.jsonl`.

| vCPUs | Boot to agent ready (s) | `sha256_256M` (s) | `xz_9_32M` (s) |
|---|---|---|---|
| 8 | 84.65, 26.00 | 0.92, 0.88 | 2.37, 2.09 |
| 16 | 26.97, 32.44 | 0.93, 0.88 | 2.23, 2.19 |

The 84.65 s boot ran while the load average rose to 18. The guest saw 16
CPUs (the `verify` step of the bench checks `nproc`), and the digest of
`sha256_256M` is the fixed one.

**Under K3.** The same at 16 vCPUs with `VMLAB_HV_JIT_CHECK=1
VMLAB_HV_JIT_CHECK_RUNS=1000` (K3a), one repeat: agent ready after
52.24 s, `sha256_256M` 0.99 s, `xz_9_32M` 2.46 s, with 11,068,939 blocks
and 83,077,753 instructions checked and no difference. The row carries
`jit_check: true`.

### What R5 found

The two workloads of the bench are single-threaded, so they do not reach
the TLBI broadcast of `3e:J7` or the IPIs at the count R5 names. A probe
at agent ready (`--suite boot --probe`) ran 16 jobs in parallel, each a
`sha256sum` of the same 32 MiB, then 16 jobs that each run `/bin/true`
200 times (3,200 forks and execs, each with its exits and TLB
invalidations), on debian-13 at 8 and 16 vCPUs in turn, three times each:

| vCPUs | 16 parallel `sha256sum` (s) | 3,200 fork and exec (s) |
|---|---|---|
| 8 | 0.66, 0.66, 0.58 | 4.36, 4.66, 4.11 |
| 16 | 0.54, 0.55, 0.53 | 4.89, 5.06, 5.23 |

The parallel computation is 15 % faster at 16 vCPUs. The process churn is
about 12 % slower (medians 4.36 s and 5.06 s), and each 16-vCPU run is
slower than each 8-vCPU run: every broadcast invalidation waits on twice
as many vCPUs. As R5 says, this is reported and not gated.

## Speed

A machine of up to 8 vCPUs runs as before: its description is unchanged,
and vmlab-hv builds the same machine.
Nothing on the emulator's path changed, so there is no before and after
of the pin of #1205 to take.

## Open

- QEMU, the troubleshooting route for aarch64, still composes `virt` with
  its default GICv2, which takes 8 vCPUs at most: a VM of more pinned to
  QEMU fails at QEMU's start. vmlab-hv is the product path.
- V4, one lock for the controller, is still open (from Y10 and Y11).
