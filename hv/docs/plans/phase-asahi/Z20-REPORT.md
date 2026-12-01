---
slug: phase-asahi-z20
kind: verification
created: 2026-12-02
card: 1469
---

# Z20 of phase asahi: stage 2 and the traps

The verification report of row Z20 of `DESIGN.md` (N4, E9 of S2). The
codes are those of the design. Every number is *measured* on helios on
2026-12-02 with QEMU 11.1.3, at the commits of the branch `card-1469`
that each section names, unless it says otherwise.

Sources read (W and S of the design): W4, the Linux tree that
`scripts/asahi-linux.sh` pins (6.18.36), for what KVM of a Linux at EL2
asks of the CPU (`arch/arm64/kvm`, `drivers/irqchip/irq-apple-aic.c`) and
for the KVM API that `kvm-guest.c` uses
(`Documentation/virt/kvm/api.rst`, `include/uapi/linux/kvm.h`); W2, m1n1
v1.9.9, for its use of VTCR_EL2 and VTTBR_EL2 (`src/hv/hv_vm.c`). QEMU is
a black box (X1): its answers in the lockstep. No Arm pseudocode (X2). The
layout of the descriptors and registers of stage 2 is general knowledge of
the architecture.

## What the card built

Each part has its mark (S1): E with the guest that exercises it, or D for
a part known from documentation only. Every part acts for a guest at EL1
or EL0 of a model with EL2 (`vmlab-v8.5-el2`, `apple-m1`) while
HCR_EL2.TGE is clear: `Context::guest`.

- **The second walk** (`mmu::walk_stage2`, `walk_stages`). With HCR_EL2.VM
  set, the regime EL1&0 translates through VTCR_EL2 (T0SZ, SL0, TG0, PS)
  and VTTBR_EL2: the 4K, 16K and 64K granules, the first level by SL0, up
  to sixteen tables side by side at the first level, S2AP for reading and
  writing, XN, the access flag, MemAttr (Device memory where its bits 3
  and 2 are clear) and the output size. Stage 1 reads its own descriptors
  through stage 2. A fault of stage 2 carries its IPA and S1PTW
  (`mmu::Stage2Fault`). A permission fault of stage 1 comes before a fault
  of stage 2 at the output of stage 1, and the TLB, which keeps both
  stages together, walks again to tell the two permission faults apart
  (`Mmu::permission_fault`). E: KVM (the guest's lazily mapped pages and
  the write protection of its dirty log).
- **The faults of stage 2 at EL2** (`Exception::Stage2Abort`). Class 0x20
  or 0x24 from a lower level, S1PTW, CM and WnR, HPFAR_EL2 with the IPA,
  FAR_EL2 with the virtual address. A data abort of a load or a store of
  one general register without write back carries ISV, SAS, SSE, SRT, SF
  and AR (`exec::access_syndrome`), as KVM needs it to emulate an access
  to a device. E: KVM (two MMIO exits).
- **The TLB of a guest.** An entry of EL1&0 holds both stages together. A
  change of VTTBR_EL2, VTCR_EL2, HCR_EL2.VM or PTW drops the entries of
  EL1&0, also those made before a change of regime: the TLB of the other
  regime keeps the controls it was made under (`Mmu::other`), and a
  change of the controls of EL1 by their `_EL12` names while EL2 runs
  drops them at the return. The `TLBI` forms by IPA (IPAS2E1, IPAS2LE1,
  their range and OS forms) drop every entry of EL1&0, more than must go
  (`Invalidation::Regime`), and so do ALLE1 and VMALLS12E1. HCR_EL2.FB
  makes the local invalidations of a guest reach every CPU. E: KVM.
- **The traps of HCR_EL2**: TWI and TWE (`WFI`, `WFE`, class 0x01), TSC
  (`SMC`, class 0x17, at itself), TVM and TRVM (the controls of the memory
  of EL1), TID1, TID2 and TID3, TACR, TIDCP (also the rows of the machine's
  hook, the Apple registers), TLOR, TSW, TPCP, TPU, TTLB and TDZ (class
  0x18), HCD as before. MDCR_EL2.TDA and TDOSA, CPTR_EL2.TCPAC, and
  CNTHCTL_EL2.EL1PCTEN and EL1PTEN with E2H set. A control of EL1 that
  traps an access of EL0 to EL1 comes first. A guest does not read a
  register inside a block that a bit of EL2 could trap
  (`sysreg::hyp_trappable`), and `WFE` of a guest ends its block. KVM
  sets TWI, TWE, TSC, TID3, TACR, TIDCP, TSW, FB, TLOR and PTW for its
  guest, and the small guest takes none of these traps: D for each,
  checked by the unit tests and the lockstep below.
- **The virtual interrupts**: HCR_EL2.VI with IMO and VF with FMO are an
  IRQ and an FIQ that EL1 takes, masked by PSTATE, the IRQ first; ISR_EL1
  of a guest shows them; `WFI` wakes on them. No virtual SError (VSE):
  the core has no SError. D: no guest of this card raises one; the
  lockstep checks them.
- **The timer offset.** CNTVCT_EL0 of a guest and the virtual timer of
  EL1, by its own names and by `_EL02`, count CNTVOFF_EL2 behind the
  system counter; the regime of EL2 has no offset (E2H). The deadline of
  the virtual timer moves with it, and a write of CNTVOFF_EL2 ends the run
  as a timer write does. E: the counter that the KVM guest reads (0x55c26
  and 0xf514 in the two runs below, near the zero KVM gives each VM).
- **VPIDR_EL2 and VMPIDR_EL2**: a guest reads them by MIDR_EL1 and
  MPIDR_EL1. They reset to the CPU's identity, as on QEMU's `max`, and the
  machine sets them beside MPIDR_EL1 at the start of each CPU. E: KVM
  writes them.
- **The registers of a GICv3 virtual CPU interface** on `apple-m1`
  (`Extensions::GICV3_VCPU`): ICC_SRE_EL1, ICC_SRE_EL2, ICH_AP0R0_EL2,
  ICH_AP1R0_EL2, ICH_VTR_EL2 (four list registers, five bits of priority
  and of preemption, SEIS, A3V, TDS), ICH_MISR_EL2, ICH_EISR_EL2,
  ICH_ELRSR_EL2 (computed from the list registers), ICH_VMCR_EL2 and
  ICH_LR0_EL2 to ICH_LR3_EL2, stored. Linux's AIC driver gives KVM a
  GICv3 with no hardware deactivation (W4), and KVM reads and writes these
  at its start and at every entry of a guest. No virtual interrupt comes
  from a list register, and ICH_HCR_EL2 still reads zero. The value of
  ICH_VTR_EL2 is ours: no source gives the M1's (D).
- **P7 for the row.** `hv/scripts/asahi-kvm-guest.sh` builds
  `tests/asahi/kvm-guest.c` static with Arm's GNU toolchain of
  `scripts/guest-toolchains.sh` (as `asahi-perf.sh` builds perf), and
  `scripts/asahi-linux.sh` takes the stage `z20`:
  `tests/asahi/linux-z20.config` (`VIRTUALIZATION`, `KVM`) over the
  configurations of Z5, with the static program in `/bin` of the
  initramfs. `hv/scripts/asahi-g1.sh` builds them for `ci::hv-gate`, which
  hands them to the seam as `VMLAB_HV_TEST_APPLE_Z20_LINUX`. `just
  asahi-z20` in `hv/` builds the inputs and runs the seam.

## The proofs of the row

### The seam: KVM in the guest starts a small guest

`linux_kvm_runs_a_small_guest_under_stage_2_of_apple_m1` in
`s1_apple.rs`: the 16K Linux at EL2 on `apple-m1` with KVM, 2 vCPUs. KVM
initialises in VHE mode (the test asserts `VHE mode initialized
successfully`). `kvm-guest` creates a VM with two memory slots of one
16K page each, the second logging its dirty pages, and one vCPU with
PSCI 0.2, and runs a guest of fourteen instructions at EL1. The guest's
first fetch and first read take translation faults of stage 2, which KVM
maps; its write to the second page takes a permission fault of stage 2
(the write protection of the dirty log); its store and load at an IPA
that no slot holds are two MMIO exits, described by ISV; it reads its
virtual counter; and its `HVC` is the PSCI call that ends it. The test
runs the program twice. Output of each run (commit `2835ed63`, the first
run; the model of the seam has not changed since but for the cold paths
of the lockstep's findings below):

```
kvm-guest: api 12, ipa 40 bits, page 16384
kvm-guest: mmio write 0x10000000, 8 bytes, 0x2b
kvm-guest: mmio read 0x10000000, 8 bytes
kvm-guest: system event 1
kvm-guest: ram 0x2b 0x123456789abcdef0, counter 0x55c26
kvm-guest: dirty 0x1
kvm-guest: ok
```

The second run gives the same lines with the counter 0xf514: KVM gives
each VM a new CNTVOFF_EL2. The log of vmlab-hv has no undefined register
or instruction.

The run of `28b56a60`, the model of the lockstep runs below, passes the
same way in 2.9 s (counters 0x5e053 and 0x10ad4), and the kernel log says
how KVM finds the CPU (F8):

```
kvm [1]: IPA Size Limit: 40 bits
kvm [1]: Non-architectural vgic, tainting kernel
kvm [1]: GICv3: no GICV resource entry
kvm [1]: disabling GICv2 emulation
kvm [1]: GICv3 with broken locally generated SEI
kvm [1]: GICv3 sysreg trapping enabled ([G0G1D], reduced performance)
kvm [1]: GIC system register CPU interface enabled
kvm [1]: vgic interrupt IRQ33
kvm [1]: VHE mode initialized successfully
```

"Broken locally generated SEI" is Linux's quirk for the M1's ICH_VTR_EL2
with SEIS set, by the part number of the core.

### The lockstep of E9

The group `el2-s2` of `tcg-a64-lockstep`
(`oracle/translate.rs`, `Builder::stage2_tables` and `stage2_controls`):
our core as `vmlab-v8.5-el2` against `-machine virt,virtualization=on
-cpu max,sve=off,sme=off,pauth=off`. An image starts at EL2, sets E2H and
RW, makes random tables of stage 2 (the granules of the profile, a first
level of one table or of tables side by side, the code and the `RET`
page for reading and execution, the tables for reading and writing, each
page of the window with a random descriptor: for reading and writing,
for reading only, for neither, without the access flag, invalid, XN,
Device memory, Normal Non-cacheable or Write-Through memory, or another
page of the window; the rest of the RAM in blocks for reading; in half
the images a block beyond the RAM), takes the descriptor of stage 2, or
its read, or its access flag, from some tables of the probes, or makes
them Device memory, writes VTCR_EL2 with random walk attributes,
VTTBR_EL2 with a random VMID, the controls of EL1 by their `_EL12` names,
and HCR_EL2 with VM and random PTW, FB, TSC, TID1, TID2, TID3, TACR, TSW,
TPCP, TPU, TDZ, TVM, TRVM, and a virtual IRQ or FIQ, and returns to the
streams of the group `mmu` at EL1. The faults of stage 2 go to a vector
table of EL2 beside that of EL1.

At `28b56a60`, `just tcg-a64-lockstep el2-s2 100000 <seed> '' '' 3 max`
in `hv/`, `VMLAB_HV_JIT=1` for K1:

| Group | JIT | Seed | Rounds | Instructions verified | Difference |
|---|---|---|---|---|---|
| `el2-s2` | off | 1 | 1,799 | 8,673,078 | none |
| `el2-s2` | on (K1) | 2 | 1,734 | 8,326,746 | none |

Each run has its 100,000 cache, TLB and address translation operations
at EL1 and EL0 under stage 2 (seed 1: 100,067; seed 2: 100,022), beside
117,340 and 116,608 loads and stores whose 126,400 and 119,663 written
bytes were each compared, over 1,796 and 1,705 halves of an address
space of stage 1 with the 4K granule and 1,802 and 1,763 with the 16K
granule, each image with its own granule and shape of stage 2.

The exceptions that both sides took with the same registers after them,
seed 1 (seed 2): the faults of stage 2 at EL2, 11,953 (12,960) data
aborts of translation, 7,746 (7,831) of permission, 6,538 (6,206) of the
access flag, 1,854 (1,922) instruction aborts of translation, 1,190
(1,005) of permission, 764 (837) of the access flag; 33,361 (30,247)
system instructions trapped to EL2 by HCR_EL2; 152,811 (135,842)
interrupts, the virtual IRQs and FIQs; and the faults of stage 1 at EL1
beside them (23,768 data aborts of permission, 23,322 of translation,
105,615 instruction aborts of translation, 6,617 alignment faults, and
the others of the report).

What the rounds did not follow, each named by the report: 72 (87) rounds
that ended at an alignment fault of Device memory of stage 2 alone (F4).
The words that the streams of `mmu` leave out stay out (WFI and WFE, the
software step).

The groups that share the changed code ran again at `28b56a60` with
20,000 operations per class, each without a difference: `el2-mmu` (seed
3: 1,092,848 instructions in 252 rounds), `mmu` with `cortex-a53` (seed
5: 894,366 in 242) and `bti` with `max-bti` (seed 6: 1,308,491 in 315),
and `el2` (seed 4: 5,369,134 in 7,136).

### Unit tests at the core

`tests/stage2.rs` (11 tests, the JIT off and on where code runs) and
`exec::tests::the_access_syndrome_names_the_size_the_register_and_the_sign`,
in `just ci::check`: loads, stores and fetches through stage 2 and an
alias; a fault of stage 2 with its ESR_EL2, FAR_EL2, HPFAR_EL2 and the
syndrome of the access, a permission fault of a read-only page, a pair
without ISV; an instruction abort of stage 2; stage 1 through stage 2,
S1PTW, and the permission fault of stage 1 before the fault of stage 2;
the traps of HCR_EL2 (TWI, TWE, TVM, TRVM, TID3, TACR, TTLB, TDZ, TSW,
TPU, HCD, TSC, TID2 at EL0 after SCTLR_EL1.UCT); MDCR_EL2.TDA,
CPTR_EL2.TCPAC, CNTHCTL_EL2; VPIDR, VMPIDR and CNTVOFF at EL1 and at
EL2; the virtual IRQ and FIQ and ISR_EL1; a new VMID and a TLBI by IPA;
`AT S1E1R` giving the IPA, `AT S12E1R` the PA or the fault with S; the
GICv3 rows on `apple-m1` alone.

## Findings

The lockstep found each of these on its way to the runs above; each is
fixed in the model, or left out of the streams with its reason.

- **F1. A permission fault of stage 2 that HCR_EL2.PTW makes** (a
  descriptor of stage 1 in Device memory of stage 2) is level 0 on QEMU's
  `max` (ESR_EL2 0x920001cc), not the level of either walk. The model
  follows.
- **F2. An alignment fault of Device memory of stage 2 alone** carries
  the syndrome of the access (ISV, SAS, SRT, SF: ESR_EL2 0x93c18021 for an
  `LDR X1`). A Device memory of stage 1 faults before stage 2 translates
  the address; one of stage 2 alone faults after the permission faults of
  both stages. The model follows.
- **F3. Device memory of stage 1 under stage 2.** In one round QEMU ran
  an unaligned `STR Q` to Device-nGnRnE memory of stage 1 (Normal memory
  of stage 2) without a fault, where the model takes the alignment fault
  of stage 1 as it does without stage 2 (seed 2, `STRQpost` at
  0x60006a91). The streams of `el2-s2` keep stage 1 Normal; the groups
  `mmu` and `el2-mmu` cover Device memory of stage 1.
- **F4. Which stage an alignment fault of Device memory of stage 2 alone
  is.** QEMU took some to EL2 as of stage 2 (an `LD3` inside one page, an
  `LDR Q` that leaves its 4K page) and some to EL1 as of stage 1 (an
  `LDP` inside one page from EL0, an `LDR W` and an `LD4` that leave
  their page), by a rule that its answers do not show. The model takes
  them as of stage 2, and translates the next page first for an access
  that leaves its page; the rounds that end at such a fault are not
  followed, and the report counts them.
- **F5. With HCR_EL2.TTLB a stream's own TLBI traps**, and after a
  changed descriptor the two TLBs keep different entries, which is no
  difference of the architecture. The streams leave TTLB out; the unit
  tests check the trap.
- **F6. A virtual IRQ goes before a virtual FIQ** on QEMU's `max`. The
  model follows. QEMU reports a virtual interrupt as a discontinuity of
  kind 1 (interrupt), and the follower now takes those.
- **F7. The walk that the lockstep and the debugger use**
  (`Mmu::trace`) read the descriptors of stage 1 at their IPA; it now
  walks both stages.
- **F8. KVM of Linux 6.18.36 on `apple-m1` needs the GICv3 virtual
  interface registers** even for a VM without an irqchip: it reads
  ICC_SRE_EL1 and ICH_VTR_EL2 at its start and writes ICH_HCR_EL2,
  ICH_VMCR_EL2 and the list registers at each entry (W4, `vgic-v3-sr.c`).

## Speed (the bench pin of #1205)

The pin of #1205, `taskset -c 14-15,30-31`, around the boot of the Z20
kernel on `apple-m1` with `kvm-arm.mode=none` on its command line (so
that the base, which has no stage 2 and no GICv3 rows, boots the same
kernel to the same shell): release builds of `next` at `c6b4a6ce` (the
base of this card) and of this card at `01e1e15a` (the model of the
seam; the later commits change only paths that a fault of stage 2
takes), alternating, helios at a load average of 7.7 to 16.4 (other
cards' jobs and the lockstep of this card ran). The time is from the
start of the process to `asahi init: shell` (`b1469/boot.py`, the script
of Z18).

| Build | 1 vCPU (s) | 8 vCPUs (s) | median, 8 vCPUs (s) |
|---|---|---|---|
| base | 2.17, 2.15, 2.19 | 5.64, 6.60, 5.91, 7.32, 6.21, 7.55, 6.74, 6.06, 7.96 | 6.60 |
| branch | 2.17, 2.17, 2.19 | 6.98, 6.89, 6.41, 6.99, 7.06, 6.40, 7.04, 6.43, 8.33 | 6.98 |

The row of 1 vCPU does not move. The row of 8 vCPUs spreads over 2.3 s
in the base and 1.9 s in the branch (the WFE spin of m1n1's secondaries,
Z2 F4, Z6), and the ranges overlap; the medians differ by 0.38 s, inside
that spread. What the card adds to a host's path: a test of HCR_EL2.VI
and VF before each block (`exception::virtual_pending`, one load of a
word that is zero there), a bit more in the key of a block, a compare of
the controls of stage 2 where the controls of EL1&0 change, and none in
the lookup of the TLB.

## Shared interfaces changed

- `vmlab-hv-tcg-aarch64`: `mmu::Fault::stage2` and `Fault::new`,
  `mmu::Stage2`, `Stage2Fault`, `Stage2Page`, `walk_stage2`,
  `walk_stages`, `Controls::stage2`, `Mmu::walk_stages_with`,
  `Mmu::permission_fault`, `Mmu::flush_regime`; `Exception::Stage2Abort`,
  `SystemTrapEl2`, `WaitTrapEl2`, `SmcTrap`, `Exception::of_data_fault`
  and `of_fetch_fault`; `Interrupt::VirtualIrq` and `VirtualFiq`,
  `exception::virtual_lines` and `virtual_pending`; `Context::guest`;
  `State::virtual_offset`; `timer::lines` and `timer::deadline` take the
  offset, `timer::count_of`; `sysreg::Denied::TrappedEl2`,
  `sysreg::hyp_traps`, `hyp_trappable`, the `HCR_*` bits,
  `Extensions::GICV3_VCPU`, `Special::IchElrsr`; `Row::needs` adds to
  what a row needs; an `MRS` or `MSR` of a row of an extension that the
  model lacks goes to the machine's register hook first, as one without a
  row (a GICv3 machine serves ICC_SRE_EL1, which `apple-m1` has as a row); `shootdown::Invalidation::Regime`;
  `exec::access_syndrome`, `Cpu::take_crossed_stage2_device`;
  `oracle::stream::Generator::stage2`, `oracle::translate::Image::stage2`.
- `vmlab-hv-vmm`: `Virt::start_state` sets VPIDR_EL2 and VMPIDR_EL2.

## What stays

- No virtual SError (HCR_EL2.VSE, VSESR): the core has no SError (N30).
- The GICv3 virtual CPU interface is registers only: no virtual
  interrupt from a list register, no ICV_ accesses of a guest, no
  maintenance interrupt. A KVM guest with an in-kernel irqchip would need
  them; the small guest has none.
- HCR_EL2.DC, CD, ID, TERR, TEA, AT, NV and later bits are stored and do
  nothing. MDCR_EL2.TPM and TPMCR trap nothing: the cores have no
  architected PMU.
- F3 and F4: the stage of an alignment fault of Device memory under
  stage 2, where QEMU's answers give no rule.
