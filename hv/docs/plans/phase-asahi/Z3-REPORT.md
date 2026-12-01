---
slug: phase-asahi-z3
kind: verification
created: 2026-12-01
card: 1439
---

# Z3 of phase asahi: the CPU model `apple-m1`

The verification report of row Z3 of `DESIGN.md`. The codes are those of
the design. Every number is *measured* on helios on 2026-12-01 at the
commits of the branch `card-1439` that each section names, unless it says
otherwise.

## What the card built

Each part has its mark (S1): E with the guest that exercises it, or D for
a part known from documentation only.

- **The setting (VQ1 = O1 of `v8x:Y9`).** The CPU model is a setting of
  the machine: `cpu_model` of the description. On the Apple M1 machine it
  is `vmlab-v8.0`, the default (the CPU of E2 that card Z2 built, with the
  identity of an M1 core and its stored rows), or `apple-m1`. Any other
  name is refused. The virt machine does not take `apple-m1`: it is not in
  `MODELS`.
- **C1, a model per vCPU and two core types.** `Virt` holds one
  `CpuModel` per vCPU (`models`, before one `model`). Under `apple-m1`
  CPUs 0 to 3 are `sysreg::APPLE_M1_ICESTORM` (part 0x22) and CPUs 4 to 7
  `APPLE_M1_FIRESTORM` (part 0x23), implementer 0x61, variant and revision
  1 and 1. `MPIDR_EL1` holds the affinity of each core (Z2). The two types
  differ in `MIDR_EL1`, in the cache geometry and in which Apple registers
  exist. The decoder and the lifters are the same. E: m1n1 (its per-core
  setup by part), Linux (`/proc/cpuinfo`).
- **C2 and C3, the ID registers.** Those of `vmlab-v8.5`, whose sets and
  system features are the feature line of an M1 less `paca` and `pacg`
  (C4, C8). `AIDR_EL1` is 0 (no `MUL53`, page compression, state
  retention across a deep WFI, AMX, TSO bit, GXF, APFLG or PSRV: W1 names
  each bit, and the model has none of them). E: Linux, m1n1 (`AIDR_EL1`
  decides that it skips GXF and deep WFI).
- **A1, the 364 rows.** `vmlab-hv-vmm/src/apple/rows.rs`: every row of
  the page "System Register Dumps" (W1), with its access (343 RW, 21 RO)
  and as its reset value the value that the page read on each core type
  under m1n1. A row that the page marks N/A on a core type does not exist
  there: 25 rows on Icestorm and 22 on Firestorm. Two rows that the page
  lacks follow: `SPRR_PERM_EL0` and `SPRR_PERM_EL1`, which read only while
  SPRR is on, so a dump with SPRR off does not list them; m1n1 writes them.
  The names are m1n1's (`cpu_regs.h`) where it has one, else the page's,
  else the encoding. `hv/docs/plans/phase-asahi/measure/asahi.py rows`
  generates the table from the page. Mark: E for the 31 registers that the
  boot below touches (U2), D for the rest.
- **A2.** A2a, the fast IPI, is Z2's; under `apple-m1` the two request
  registers are write-only (the page cannot read them) and `IPI_CR_EL1`
  starts at the page's 0x1800. A2b is the entry at EL2 (Z5). A2c, A2f and
  A2g are stored rows. A2d and A2e: see F1 and F2. A2h: `MIDR_EL1`,
  `MPIDR_EL1` and `AIDR_EL1` as above; `ACTLR_EL1` stays the table's row.
- **A5c, the Undefined hook.** The machine's instruction hook runs `sdsb`
  in its four forms (`0x00201460` to `0x00201463`) as a barrier. Every
  other word of the Apple range stays undefined and is named in the CPU's
  log. Mark D: no guest of this card uses it.
- **The loud log (U2).** The first access of the machine to each Apple
  register, in each direction, is a line at `info` of the log of
  vmlab-hv: `apple: core N reads|writes NAME first`.

## Findings

- **F1. A2d, `SIQ_CFG_EL1` = 3, is not built.** W1 says that a core that
  writes 3 there gets no IRQ from the AICv2. The M1 has AIC version 1, and
  the page reads 3 there on both core types under m1n1. So the row is
  stored, with the page's 3 as its reset value, and stops nothing.
- **F2. The two behaviour bits of A2e show nothing here.** m1n1 sets the
  bits of HID4 and EHID4 that disable `DC` by address and clears those of
  HID1 and EHID20 that make `SMC` trap to EL2. The emulator has no cache,
  so a `DC` by address does nothing with or without the bit, and a model
  without EL2 has no level to trap `SMC` to. Both are stored (D). The SMC
  trap is a candidate for Z5, which brings EL2.
- **F3. `evtstrm` needs a kernel option.** The test kernel of Z2 is
  `allnoconfig` with ours over it, which turns off
  `CONFIG_ARM_ARCH_TIMER_EVTSTREAM`, and the feature line then lacks
  `evtstrm`. `tests/asahi/linux-g1.config` turns it on. A distribution's
  kernel has it.
- **F4. m1n1 at EL1 touches no register of the page that the table lacks.**
  Of the 70 Apple names that m1n1 v1.9.9 uses outside its hypervisor, 21
  are not in the page: the GXF bank (used only when `AIDR_EL1` says GXF),
  `HID26`, `HID27`, the counter redirect and the CTRR "C" range (later
  chips only), `IPI_RR_GLOBAL_EL1` (write-only) and the two SPRR permissions (added
  as rows). The boot below confirms it: no undefined access.
- **F5. The 4K test kernel on a 16K CPU.** `apple-m1` has the 16K granule
  of `vmlab-v8.5` beside 4K. m1n1 and the 4K kernel of Z2 run on it
  unchanged.

## U3: the ID register fields that C2 leaves open

No open text gives the ID register values of an M1 (C2). Each field below
is set on this basis:

| Field | Value | Basis |
|---|---|---|
| `MIDR_EL1` implementer, part | 0x61, 0x22 and 0x23 | W1 "System Registers" |
| `MIDR_EL1` variant, revision | 1, 1 | ours (Z2) |
| `REVIDR_EL1` | 0 | ours |
| `MPIDR_EL1` affinity | `0x0`-`0x3`, `0x10100`-`0x10103` | W1, W4 `t8103.dtsi` |
| `AIDR_EL1` | 0 | W1 for the bits, this model for their values (C8) |
| `ID_AA64PFR0_EL1` EL0, EL1 | AArch64 only | E1: no AArch32 |
| `ID_AA64PFR0_EL1` EL2 | absent | the model has no EL2 before Z5 |
| `ID_AA64PFR0_EL1` EL3 | absent | E1 |
| `ID_AA64PFR0_EL1` FP, AdvSIMD | 1 (half precision) | the feature line (`fphp`, `asimdhp`) |
| `ID_AA64PFR0_EL1` GIC | 0 | the M1 has an AIC (H4) |
| `ID_AA64PFR0_EL1` RAS, DIT | 1, 1 | `vmlab-v8.5`; DIT from the line (`dit`), RAS ours |
| `ID_AA64PFR1_EL1` SSBS | 2 | the line (`ssbs`) |
| `ID_AA64ISAR0_EL1`, `ID_AA64ISAR1_EL1` | those of `vmlab-v8.5` | the line, field by field (C3) |
| `ID_AA64ISAR1_EL1` APA, API, GPA, GPI | 0 | C4: no pointer authentication yet |
| `ID_AA64MMFR0_EL1` TGran4, TGran16, TGran64 | yes, yes, no | C5 |
| `ID_AA64MMFR0_EL1` PARange, ASIDBits | 40 bits, 16 | ours |
| `ID_AA64MMFR1_EL1`, `ID_AA64MMFR2_EL1` | those of `vmlab-v8.5` | PAN from m1n1's use of it, `uscat` from the line, the rest ours |
| `ID_AA64DFR0_EL1` | the table's | ours |
| `CTR_EL0`, `DCZID_EL0`, `CLIDR_EL1` | the table's | ours |
| `CCSIDR_EL1` | the published sizes of each core type's caches, 64-byte lines, ways ours | C1 |

## The proofs of the row

### P2 for the rows and the fast IPI

`cargo test -p vmlab-hv-vmm --lib apple` at `a3e00643`: 19 passed (the
15 of Z1 and Z2, and four of Z3). The four run flat images of our own,
with no firmware, on `Cpu<FlatMemory>` with the model of the core and the
machine's hooks:

- `each_documented_register_reads_its_value_and_takes_a_write_under_its_access_on_both_core_types`:
  on CPU 0 (Icestorm) and CPU 4 (Firestorm), for each of the 366 rows and
  the two request registers, `MRS`, `MSR` of a pattern and `MRS` again,
  with a vector of the Undefined Instruction exception that records it. A
  row reads its value of the core type; a read-write row keeps the
  pattern; a write of a read-only row is undefined and leaves its value;
  a row of the other type is undefined in all three; the request
  registers are write-only.
- `the_fast_ipi_runs_in_its_four_kinds_from_an_image`: now, deferred,
  retract and "no wake", by `IPI_RR_GLOBAL_EL1` from an image.
- `sdsb_is_a_barrier_and_the_rest_of_the_apple_range_is_undefined`.
- `the_two_core_types_of_apple_m1_have_their_identity_and_the_sets_of_vmlab_v8_5`.

### Seam

`m1n1_names_both_core_types_and_linux_prints_the_feature_line_of_apple_m1`
(`s1_apple.rs`, `just asahi-z3`), a release build at `a3e00643`, m1n1
v1.9.9 and the Linux 6.18.36 of Z2 on the machine with `cpu_model =
"apple-m1"` at 8 vCPUs: passed. m1n1 prints `CPU: M1 Icestorm` four times
and `CPU: M1 Firestorm` four times, the log of vmlab-hv has no line of an
undefined register or instruction, Linux reaches the shell after 2.9 s
(16,860,849,264 instructions over the eight vCPUs), and every one of the
eight CPUs of `/proc/cpuinfo` has implementer 0x61, its part (0x022 for
CPUs 0 to 3, 0x023 for 4 to 7) and the feature line

```
fp asimd evtstrm aes pmull sha1 sha2 crc32 atomics fphp asimdhp cpuid asimdrdm jscvt fcma lrcpc dcpop sha3 asimddp sha512 asimdfhm dit uscat ilrcpc flagm ssbs sb dcpodp flagm2 frint
```

which is the line of an M1 (`3d`, "The M1 machine") less `paca` and
`pacg` (C8). The only access that no device decoded is Linux's read of
the second serial port (`0x2_3520_8004`, N27), as in Z2.

`just asahi-z2` at `a3e00643` (every test of `s1_apple.rs`, the default
model in all but the Z3 test): 6 passed, 0 failed; the Z7 boot skipped
for its inputs.

### U2: the Apple registers that the boot touches

From the loud log of the seam, at EL1 (the EL2 half of U2 waits for the
entry at EL2, Z5). m1n1 on the Icestorm boot CPU reads and writes `HID5`,
`EHID4`, `EHID9`, `EHID10`, `EHID20`, `CYC_OVRD`, `ACC_CFG`, writes
`SIQ_CFG_EL1`, `AMX_CTX_EL1`, `AMX_CTL_EL1`, `SPRR_CONFIG_EL1`,
`SPRR_PERM_EL0`, `SPRR_PERM_EL1` and `IPI_RR_GLOBAL_EL1`; on a Firestorm
core it reads and writes `HID0`, `HID1`, `HID3`, `HID4`, `HID6`, `HID7`,
`HID9`, `HID11`, `HID13`, `HID14`, `HID16`, `HID18` and `HID21`. Linux
reads and writes `PMCR0` and `UPMCR0`, reads and writes `IPI_SR_EL1`, and
writes `IPI_RR_LOCAL_EL1`: 31 registers, 54 first accesses by register
and direction; nothing else of the 366 rows.

## Speed

The pin of #1205 for one vCPU on an idle helios, `14-15,30-31`, under
`taskset`, around the Apple boots of Z2 and Z3: release builds of `next`
at `19a257b2` (the base of this card, `cargo build --release -p
vmlab-hv`) and of this card at `a3e00643`, alternating, three rounds,
with the load average of helios at the start of each between 5.0 and
16.4. The time is from the start of the process to the shell of the
initramfs; the 1 and 2 vCPU boots are the default model, the last column
is `apple-m1` at 8 vCPUs.

| Build | 1 vCPU (s) | 2 vCPUs (s) | 8 vCPUs (s) | 8 vCPUs, `apple-m1` (s) |
|---|---|---|---|---|
| base | 2.1, 2.1, 2.1 | 2.3, 2.3, 2.4 | 30.9, 25.4, 24.6 | |
| branch | 2.1, 2.1, 2.2 | 2.3, 2.4, 2.3 | 28.2, 24.2, 25.5 | 27.1, 24.9, 28.0 |
| median, base / branch | 2.1 / 2.1 | 2.3 / 2.3 | 25.4 / 25.5 | 27.1 |

The two builds boot in the same time. Eight vCPUs on four host CPUs are
slow on both because of the WFE spin of m1n1's secondaries (Z2 F4): each
spins on its spin table until Linux takes it, and they share the four
CPUs. Unpinned, the same boot reaches the shell in 2.9 s on both models
(the seam above and `just asahi-z2`). The instructions to the shell at 1
vCPU are 1.45 to 1.46 billion on both builds.

The aarch64 boot row of the bench (`bench/run.py --arch aarch64 --suite
boot --guest debian-13`) did not run: its inputs, the AAVMF pair of an
earlier bench and the template, are not on helios now. The card changes
the `virt` path only where a CPU starts or a snapshot restores (the model
of the vCPU is read from a list), not in a loop of the CPU.

## Shared interfaces changed

- `vmlab-hv-tcg-aarch64`: `sysreg::APPLE_M1_ICESTORM` and
  `APPLE_M1_FIRESTORM`.
- `vmlab-hv-vmm`: `Virt::model` became `Virt::models`, one per vCPU;
  `apple::cpu::{Model, Access, AppleRow, model, instruction}`,
  `Cores::with_model` and `Cores::rows`; the Apple machine takes
  `cpu_model`.

## Open

- EL2 in the identification and the entry at EL2, with A2b and the SMC
  trap bit of F2: Z5.
- Pointer authentication (`paca`, `pacg`): `v8x:Y13`, then N30.
- The behaviour of the rows marked D (A3, A4).

## Sources read

W1, the Asahi pages "System Register Dumps", "System Registers" and
"Apple Proprietary Instructions" (at `91f1406b`). W2, m1n1 v1.9.9 (MIT):
`src/cpu_regs.h`, `src/chickens.c`, `src/chickens/icestorm.c`,
`src/chickens/firestorm.c`, `src/memory.c`, `src/utils.c`, `src/utils.h`,
`src/smp.c`, `src/startup.c`, `src/exception.c`, `src/kboot.c`,
`src/gxf.c`. Read for facts, nothing copied but the register values and
names of the table. No Apple file, no Apple device tree, and no file
under QEMU's `target/arm` (D1, X1).
