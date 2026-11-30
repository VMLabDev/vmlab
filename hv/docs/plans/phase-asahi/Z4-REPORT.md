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
`Extensions::EL2`, EL2 1 in `ID_AA64PFR0_EL1` and VH 1 in
`ID_AA64MMFR1_EL1`. HCR_EL2.E2H reads as one and ignores a write (E1). That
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

PLACEHOLDER

## Speed

PLACEHOLDER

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
