---
slug: phase-asahi-z4
kind: verification
created: 2026-11-30
card: 1389
---

# Z4 of phase asahi: EL2 with VHE in the aarch64 core

The verification report of row Z4 of `DESIGN.md` (E3 to E8 of S2). The
codes are those of the design. Every number is *measured* on helios on
2026-11-30 with QEMU 11.1.3, at the commits of the branch `card-1389` that
each section names, unless it says otherwise. No machine uses EL2 yet: the
entry at EL2 is Z5.

## What the card built

The CPU model `vmlab-v8.5-el2` (`sysreg::V8_5_EL2`) is `vmlab-v8.5` with
`Extensions::EL2`, EL2 1 in `ID_AA64PFR0_EL1`, VH 1 in `ID_AA64MMFR1_EL1`,
and the 52 bits of physical address of its leader (PARange 6), so that an
address above 40 bits with the MMU off is an external abort on both sides
(the M1 brings its own size, Z3). HCR_EL2.E2H reads as one and ignores a write (E1). That
fixes a choice that the rest builds on: at EL2 the redirection of E2H
depends on the level alone, and the regime of EL2 alone (E2H clear) does
not exist on this CPU. `vmlab-v8.0` and `vmlab-v8.5` have none of it: every
row of EL2 needs the extension, and a state of theirs is never at EL2.

- **E3, the registers.** 37 rows of EL2 in `sysreg.rs`, each reached at
  EL2 only (`Row::el2`, `Row::at_el2`): VPIDR, VMPIDR, SCTLR, ACTLR, HCR,
  MDCR, CPTR, HSTR, HACR, TTBR0, TTBR1, TCR, VTTBR and VTCR (stored until
  E9), SPSR, ELR, SP_EL1, AFSR0, AFSR1, ESR, FAR, HPFAR, MAIR, AMAIR, VBAR,
  RVBAR, ICH_HCR (reads zero), CONTEXTIDR, TPIDR, CNTVOFF (stored until
  E9), CNTHCTL and the six registers of the two timers of EL2. RVBAR_EL1 is
  undefined on a model with EL2, as on the leader.
- **E4, the names of E2H.** `sysreg::E2H_PAIRS` and `sysreg::ALIASES`,
  turned into two tables at build time (`redirect`, `redirect_at`): at EL2
  an EL1 name reaches the register of EL2, and the 22 names `_EL12` and
  `_EL02` reach those of EL1 and EL0. At EL0 under TGE the timers of EL0
  are those of EL2. The controls that EL0 runs under come from the regime:
  `State::sctlr` and `State::cntkctl` give SCTLR_EL2 and CNTHCTL_EL2 under
  TGE, and CPTR_EL2 has the layout of CPACR_EL1 (`State::refresh`). Under
  TGE an access of EL0 to the debug channel traps to EL2 (TDE and TDA act
  as set). The lifter reads a stored word inside the block only where the
  name reaches its own row.
- **E5, the exceptions.** `exception::target_el`: EL2 takes what comes
  from EL2 and from EL0 under TGE, an `HVC` from EL1, an FP access that
  CPTR_EL2 traps and CPACR_EL1 does not, and the interrupts that TGE, IMO
  and FMO route there; `pending` takes an interrupt that goes to a higher
  level whatever PSTATE masks, and none that goes to a lower one. The entry
  writes the bank of its level, sets PAN at an entry to EL2 under TGE as
  SCTLR_EL2.SPAN says, and takes DSSBS of the target's SCTLR. A return from
  EL2 reads SPSR_EL2 and ELR_EL2, and a return to EL1 under TGE is illegal
  (`legal_return`). `HVC` on a model with EL2 is the exception of class
  0x16, or undefined with HCR_EL2.HCD; `SMC` stays the call of the machine.
  `LDTR` and `STTR` at EL2 are accesses of EL0 only under TGE.
- **E6, the regime EL2&0.** `mmu::Regime::El20` with the controls of EL2
  (`Regime::rows`). The softmmu TLB keeps one table per regime, the
  current one first: a change of regime swaps them, so a lookup reads the
  first table as before and keeps the entries of the other regime. The fast
  TLB of compiled code and the jump cache hold one regime at a time and are
  emptied at a change of regime, which only a hypervisor with a guest at
  EL1 makes (E9); the host kernel and its programs at EL0 are one regime.
  A TLB invalidation names its regime (`shootdown::Invalidation`). The
  `TLBI` forms of EL2 (ALLE2, VAE2, VALE2 and their IS and OS forms, the
  range forms, ALLE1 and VMALLS12E1 as a drop of everything, the IPA forms
  as nothing until E9), the EL1 forms acting on EL2&0 at EL2 under TGE, and
  `AT S1E2R`, `S1E2W` and the S12 forms (the stage 1 of EL1&0 without a
  stage 2). `AT S1E1*` at EL2 under TGE translates in EL2&0, as the leader
  does.
- **E7, the timers.** Four timers in `System::timers` (`timer::PHYSICAL`
  to `HYP_VIRTUAL`) and four lines in `timer::Lines`. A machine without EL2
  wires the first two, as before.
- **E8, the lockstep.** The groups `el2` and `el2-mmu` of
  `tcg-a64-lockstep` (`oracle/system/el2.rs`): our core as
  `vmlab-v8.5-el2` against `-machine virt,virtualization=on -cpu
  max,sve=off,sme=off,pauth=off` under T2 to T5 of `v8x`. An image sets
  E2H, TGE and RW first and never clears E2H. `el2` runs the streams of the
  group `system`: the redirected names, the names of EL2, `_EL12` and
  `_EL02`, entries and returns between EL0 and EL2, the timers. `el2-mmu`
  runs the streams of `mmu` in the regime EL2&0, with the `TLBI` and `AT`
  forms of EL2 among them. The compared registers are those of `system`
  and every register of EL2 that a write changes, SP_EL2 among them.

`a64_sysprobe --el2` probes QEMU at EL2 with E2H and TGE
(`tests/qemu-max-el2-sysregs.txt`).

## The proof

The row asks for the group `el2` with 100,000 instructions per stream kind
without a difference, `3e:K1` and `3e:K2` for the changed keys of the TLBs,
and bench rows that do not move for `vmlab-v8.0`.

**E8, the lockstep**, at `eda8692a`, `just tcg-a64-lockstep <group> 100000
<seed> '' '' 3 max` in `hv/`, `VMLAB_HV_JIT=1` for K1:

| Group | JIT | Seed | Rounds | Instructions verified | Difference |
|---|---|---|---|---|---|
| `el2` | off | 1 | 35,407 | 26,026,578 | none |
| `el2` | on (K1) | 2 | 35,536 | 25,931,298 | none |
| `el2-mmu` | off | 1 | 1,272 | 5,570,986 | none |
| `el2-mmu` | on (K1) | 2 | 1,307 | 5,772,733 | none |

Every format class of the streams has at least 100,000 verified
instructions in each run of `el2` (seed 1: `MRS` 4,892,040, `MSR`
4,660,191, `ERET` and the other returns 1,490,033, `SVC`, `HVC`, `BRK` and
the rest of the exception generation 281,576, the PSTATE forms 100,001),
and `el2-mmu` has 100,018 (seed 1) cache, TLB and address translation
operations at EL2 and EL0 in the regime EL2&0, beside 117,269 loads and
stores whose 167,142 written bytes were each compared, over 1,230 halves
of an address space with the 4K granule and 1,314 with the 16K granule.

The exceptions that both sides took with the same registers after them, in
`el2` with seed 1: 796,962 undefined instructions, 594,280 instruction
aborts (external) and 3,423 (address size), 166,089 `SVC`, 98,141 FP
traps, 70,221 PC alignment faults, 44,866 trapped system instructions,
37,201 `BRK`, 31,230 illegal execution states (the returns to EL1 under
TGE among them) and 12,623 `HVC`. In `el2-mmu` with seed 1: 79,271
instruction aborts (translation), 28,478 data aborts (permission), 25,719
(translation), 14,597 (address size), 10,632 (external on a walk), 9,102
(alignment), 5,958 (access flag) and the others of the report. The JIT run
of `el2` compiled 5,446,480 blocks and refused none.

What the rounds of `el2` with seed 1 did not follow, each named by the
report: 649 writes of a bit outside the mask of the model (T4), 218 writes
of HCR_EL2 other than E2H, TGE and RW (E9), 195 SCTLR writes that turn the
MMU on without tables, 142 bits of CNTHCTL_EL2 that the model does not
have, 93 traps of CPTR_EL2 beyond FPEN (E9), 85 timers whose status
depends on the host's time, 46 software steps, 25 tagged addresses.
Three rounds ended at a word of a feature outside the model (T3: `ADDG`,
`SMIN`).

**K2**, the block differential: `tests/jit.rs`
`compiled_blocks_at_el2_leave_what_the_interpreter_leaves`, 3,000 rounds
of `jitdiff::run_el2` at EL2 and at EL0 under TGE on `vmlab-v8.5-el2`, in
`just ci::check`. The rounds of `vmlab-v8.0` and `vmlab-v8.5` are those of
before: their TLB is read as before (the first table of `Mmu::tlbs`).

**The registers against the probe**: `sysreg/tests.rs`
`at_el2_the_rows_of_el2_are_what_qemus_max_answers_outside_the_allow_list`
compares every encoding at EL2 with E2H and TGE with the probe of QEMU's
`max` (166 registers that both have, every row of EL2 writing no bit that
QEMU does not keep, and the allow-list `EL2_LEFT_OUT`), and checks that
every row of EL2 is undefined at EL1 and on `vmlab-v8.5`. `tests/el2.rs`
holds ten tests of E3 to E7 with the JIT off and on: the rows at EL2
only, E2H reading as one, the names of E2H, the exceptions of EL0 under
TGE, the FP trap of CPTR_EL2 at EL1 with TGE clear (to EL2, or to EL1 where
CPACR_EL1 traps first), `HVC` and the illegal return to EL1, the routing of the interrupts,
the regime EL2&0 with its TLB, a change of regime that keeps the entries
of each, and the timers of EL2 with their lines.

## Speed (the bench pin of #1205)

The aarch64 boot row, `bench/run.py --backend vmlab-hv --arch aarch64
--vcpus 1 --suite boot --guest debian-13 --repeats 3` (the bench picks the
pin: `14-15,30-31`; the CPU model of the machine is `vmlab-v8.0`), release
builds of `next` at `ccdc62d3` (the base of this card) and of this card at
`eda8692a`, each in an exported tree with its own target directory, the
AAVMF pair of `bench-1217/fw` on helios, `VMLAB_HV_TEST_VM_LIMIT=8`, on
helios on 2026-11-30, alternating:

| Round | Build | Boot to agent ready (s) | Median | Boot MIPS (median) | Load average at the start |
|---|---|---|---|---|---|
| 1 | base | 29.95, 32.13, 30.16 | 30.16 | 593 | 9.1 |
| 1 | branch | 30.51, 31.13, 78.97 | 31.13 | 576 | 5.4 |
| 2 | base | 36.28, 42.03, 49.22 | 42.03 | 437 | 14.1 |
| 2 | branch | 32.44, 31.13, 33.95 | 32.44 | 565 | 9.8 |

The quiet medians are 30.16 s and 31.13 s for base and branch in round 1
and 32.44 s for the branch in round 2. The repeat of 78.97 s and the
second round of the base ran while other cards' jobs raised the load on
helios (the load average rose to 14 during the third repeat of round 1 of
the branch). The rows differ by less than the spread of one build across
rounds, so the row did not move by more than the noise of the host. What
the card changes on the path of `vmlab-v8.0`: a test of the level or of
`HCR_EL2.TGE` where the core reads SCTLR, CNTKCTL or CPACR for EL0
(`State::sctlr`, `State::cntkctl`, `State::refresh`), a test of the model
at an exception entry, a return and a pending interrupt, and none in the
lookup of the TLB, which reads its first table as before. The eight rows
are in `hv/bench/history/aarch64.jsonl` with the commit of each build.

## Differences that stay

- **QEMU's registers that the model leaves out at EL2**, each with its
  reason in `sysreg/tests.rs` (`EL2_LEFT_OUT`): the registers of later
  versions than v8.5 (SCTLR2, HCRX, TCR2, the fine-grained traps, GCS, the
  permission indirection, ECV's CNTPOFF, MEC), VNCR of nested
  virtualization, the virtual SError of RAS (VSESR, VDISR, with E9),
  RMR_EL2, and the AArch32 registers. ICH_HCR_EL2 is ours alone (no GICv3
  on the leader's machine).
- **No stage 2 and no trap of a hypervisor** (E9): VTTBR_EL2, VTCR_EL2,
  CNTVOFF_EL2 and the trap bits of HCR_EL2, MDCR_EL2 and CPTR_EL2 beyond
  FPEN are stored and do nothing. The streams leave them out.
- **The fast TLB and the jump cache keep no regime in their entries**: a
  change of regime empties them (E6 above).

## Found by the lockstep and the probe

- The leader's plugin reads an EL1 name at EL2 as the register that E2H
  takes it to, but for the timers of EL0, which keep their own words
  (`oracle::plugin_row`).
- Until the prelude has set E2H on the leader, its plugin reads an EL1 name
  as the register of EL1: a round of `el2` compares the system registers
  from the instruction after the prelude, and takes the leader's values of
  the registers of EL2 there, whose reset is not architectural.
- Under TGE the debug channel of EL0 traps to EL2.
- RVBAR_EL1 does not exist with EL2.
- QEMU 11.1.3 stops on an assertion (`target/arm/tcg/translate.c:254,
  get_a32_user_mem_index: code should not be reached`) when a return from
  EL2 under E2H and TGE to an AArch32 state goes on into A32 code: the
  streams of `el2` save no AArch32 state.
