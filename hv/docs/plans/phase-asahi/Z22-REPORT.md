---
slug: phase-asahi-z22
kind: verification
created: 2026-12-02
card: 1516
---

# Z22 of phase asahi: a second guest (OpenBSD), deep WFI, the SError

The verification report of row Z22 of `DESIGN.md` (stage G4, P8, N28, N29,
N30). The codes are those of the design. Every number is *measured* on
helios on 2026-12-02 at the commits of the branch `card-1516` that each
section names, unless it says otherwise.

## Sources read

- W7, OpenBSD (ISC), from `github.com/openbsd/src` at its head of
  2026-12-02: `sys/dev/fdt/exuart.c` and `exuartreg.h` (the S5L flavour of
  its serial driver, F1), `sys/arch/arm64/stand/efiboot/efiboot.c` and
  `conf.c` (where the EFI loader takes its kernel), `sys/arch/arm64/arm64/
  cpu.c` (the names of the ID fields in its CPU line).
- W1, the Asahi page "System Registers" (`docs/hw/cpu/system-registers.md`
  at its head of 2026-12-02): `CYC_OVRD` (bit 0 "Disable WFI Return", bits
  25:24 "OK To Power Down", 3 forcing it down), `L2C_ERR_STS` (bit 1
  recursive, bit 7 access fault, bit 39 the SError, bit 56 write-1-to-clear,
  cluster-level), `L2C_ERR_ADR` (the address, the kind in bits 57:55, the
  core in bits 62:61), `L2C_ERR_INF` (1 for an access to unmapped space).
- W2, m1n1 v1.9.9 (MIT): `src/utils.c` and `src/utils_asm.S` (`deep_wfi`:
  `CYC_OVRD` mode 3 around a `WFI` that saves the callee-saved registers),
  `src/smp.c` (the reset-address re-entry after a deep `WFI`),
  `src/chickens.c` (the retention on at boot), `src/exception.c` (it reads
  and clears the L2 error registers in its handlers), `src/cpu_regs.h`.
- Read for facts, nothing copied. No Apple file, no Apple device tree and
  no macOS boot chain in the boot, the repo or CI (D1, O32). QEMU's source
  was not read (X1); no Arm pseudocode (X2).

## What the card built

Each part has its mark (S1): E with the guest that exercises it, or D for
a part known from documentation only.

- **P8, OpenBSD to a shell on the serial port.** `hv/scripts/asahi-openbsd.sh`
  fetches the OpenBSD 8.0 arm64 release's `BOOTAA64.EFI` and `bsd.rd`,
  pinned by sha256, and writes a GPT disk in blocks of 4096 bytes with one
  ESP (FAT32 in 4096-byte sectors) that holds the loader as
  `EFI/BOOT/BOOTAA64.EFI` and the installer kernel as `/bsd`. The Mach-O
  is P7's m1n1 v1.9.9 with the Linux 7.3.7 tree of the J274 and U-Boot
  2025.10, and `chosen.asahi,efi-system-partition`. U-Boot starts the
  loader from the removable-media path; the loader finds no OpenBSD
  disklabel on its disk and takes `esp0a:/bsd` (`devboot`). This is the
  ESP route of a real M1's install, without the APFS stub. `just asahi-z22`
  in `hv/` builds it and runs the test at the seam S1,
  `vmlab-hv-tests/tests/s1_apple_openbsd.rs`.
- **F1, the first fix that OpenBSD needed** (`vmlab-hv-devices/src/apple/uart.rs`).
  OpenBSD's console stopped after the first sixteen bytes of the first
  userland write (`erase ^?, werase ^W, kill ^U, in`). Its
  `exuart_s5l_intr` reads `UTRSTAT`, refills the transmit FIFO from the
  handler, and only then writes back the status it read. The port set
  `TXTHRESH` at once at each write of `UTXH`, so the write-back cleared the
  crossing of the refill, and no interrupt came again. On the wire the
  FIFO drains after the write, so the crossing comes after the clear. The
  port now owes one crossing for bytes written while the status is set,
  and a write that clears the status raises it again at once. Linux, which
  clears the status before it refills, sees the same as before (its test
  is unchanged), and m1n1 polls. E: OpenBSD.
- **F2, the second fix that OpenBSD needed** (`vmlab-hv-devices/src/apple/
  rtkit.rs`). With N29 on, OpenBSD panicked after `aplsmc0 at simplebus0`:
  `SError: ... esr bf000000`, `L2C_ERR_ADR` a read of physical address 0.
  The RTKit model acknowledged the AP's power state `ON` and then wrote
  its system log entry ("SMC is on"). OpenBSD's `aplsmc` polls the mailbox
  while cold and takes the first message after a command as its answer
  (`rtkit_poll`), so it took the log entry as the answer to its request for
  the SRAM address, kept 0 as that address and read it. Linux's `macsmc`
  waits for the answer by its type and did not see the difference. The
  coprocessor now writes the log entry first, and the acknowledgement is
  the last message of the power-up. Before N29 the read of address 0 was
  lost in silence, and OpenBSD went on with an SMC that answered nothing.
  E: OpenBSD.
- **N30, pointer authentication on `apple-m1`** (C4). Both core types have
  FEAT_PAuth with an IMPLEMENTATION DEFINED algorithm: API 1 and GPI 1 in
  `ID_AA64ISAR1_EL1`, no PAuth2, no FPAC, the keys as registers. The real
  chip's function is Apple's and not documented (X1), and a guest makes
  and checks its codes on the same CPU, so it cannot tell: the model has a
  function of ours (C4), `helpers::pauth::folded_multiply` (F3). The
  instructions are those of `vmlab-v8.5-pauth` (card Y13). The keys and the
  instructions exist where APA or API says so (`sysreg::IdField::or_shift`),
  and the level of PAuth2 and FPAC comes from whichever of the two is set.
  E: OpenBSD prints `API` and `GPI` and signs its return addresses. Linux
  prints `paca pacg` where its kernel has `CONFIG_ARM64_PTR_AUTH` (the
  distribution kernel of Z16, whose test checks that line: below; P7's
  test kernel is built from allnoconfig and has not, so `s1_apple.rs`
  keeps its line).
- **F3, the cost of the PAC function** (`vmlab-hv-tcg-aarch64/src/helpers/
  pauth.rs`, found in review). With QARMA5, the function of
  `vmlab-v8.5-pauth`, Fedora's kernel took twice as long to agent ready
  (below): it signs and checks the return address of nearly every
  function, and each code is one QARMA5 computed in software.
  `apple-m1` now computes a function of ours, `folded_multiply`: three
  64-by-64-bit multiplications folded by XOR over the pointer, the
  modifier and both halves of the key, each step XORing its input back so
  that no modifier or key makes the code independent of the pointer. A
  guest cannot tell the difference (C4). The cost is strength: the
  function is keyed but is not a cipher, so an attacker inside the guest
  who collects signed pointers faces less than QARMA5. vmlab's machines
  are labs, and the design picked a function of ours for C4 already.
  `vmlab-v8.5-pauth` keeps QARMA5, which QEMU's lockstep checks. E:
  Fedora and OpenBSD.
- **N29, the SError of an unmapped access.** Inside the device range of
  `/arm-io` (from `0x2_0000_0000` to RAM) an address that no device decodes
  stays tier T3: it reads 0 and a write is lost, because a real M1 has a
  device there that the machine lacks. Outside that range and RAM the M1
  maps nothing. An access there reads 0, and the core that made it
  (`vcpu::emulated::current`) fills the L2 error registers of its cluster:
  `L2C_ERR_STS` bit 7, and bit 1 where bit 7 was set already;
  `L2C_ERR_ADR` the address with the kind (5 a write, 6 a read) and the
  core; `L2C_ERR_INF` 1. With bit 39 of `L2C_ERR_STS` set, as the page's
  value from iBoot has it, the core takes an SError: the core has a new
  asynchronous exception (`exception::Interrupt::SError`), masked by
  PSTATE.A, routed to EL2 by HCR_EL2.AMO or TGE, at the vector offset
  0x180, which the machine raises through the core's lines
  (`exec::Lines::serror`, kept in `State::serror` until taken and in a
  snapshot). The two fault bits of `L2C_ERR_STS` clear on a write of 1
  while its bit 56 is set, as m1n1 clears them, and a write of any of the
  three reaches every core of the cluster. Ours, each where no open text
  that this card read says: the syndrome `0xbf000000` (IDS with an
  IMPLEMENTATION DEFINED syndrome of 0), the SError before a FIQ when both
  wait, and that the access completes with 0 before the SError. The CPU of
  the bring-up never raises it. D: no guest of this card makes such an
  access (below).
- **N28, deep WFI.** Under `apple-m1`, a `WFI` that waits while `CYC_OVRD`
  forces the power down (bits 25:24 3) with the return disabled (bit 0)
  loses the state of the core: when it wakes it starts at the reset
  address in its CPU implementation registers, at EL2 with every
  interrupt masked, its registers and its Apple registers at their reset
  values, as a start by the CPU start block gives it. The vCPU takes the
  new state when it stops in the `WFI` (`EmulatedVcpu::set_wait_hook`), so
  a `WFI` that a pending interrupt ends at once keeps the state, as the
  chip does not power down then. With the retention on, as m1n1 runs its
  `deep_wfi`, the `WFI` keeps the state. D: no guest of this card turns
  the retention off.

## The proof of the row

The seam (S1). `just asahi-z22` in `hv/` at commit `871a9b012`, the
same code as `492ec0a38` but for formatting, a test of F2's order and a
guard in the script
(`vmlab-hv-tests/tests/s1_apple_openbsd.rs`, release build, 8 vCPUs):

```
Z22: m1n1 v1.9.9 at 0.0 s
Z22: U-Boot 2025.10 at 0.2 s
Z22: OpenBSD/arm64 BOOTAA64 at 2.5 s
Z22: OpenBSD 8.0 at 9.9 s
Z22: the installer asks at 18.5 s
Z22: the shell at 18.5 s
P6: every T1 line, 16 in all
N30: cpu0: TLBIOS+IRANGE,TS+AXFLAG,FHM,DP,SHA3,RDM,Atomic,CRC32,SHA2+SHA512,SHA1,AES+PMULL,SPECRES,SB,FRINTTS,GPI,LRCPC+LDAPUR,FCMA,JSCVT,API,DPB+DCCVADP,ASID16,PAN+ATS1E1,LO,HPDS,VH,IDS,AT,DIT,RAS,AdvSIMD+HP,FP+HP,SSBS+MSR
the disk: sd0: 302MB, 4096 bytes/sector, 77312 sectors
P6: no attach line names an error
Z22: hw.model=Apple Icestorm r1p1; hw.ncpufound=8
test result: ok. 1 passed; 0 failed
```

At `a8b256af2` (F3) the same test passed again with the same lines: the
shell at 18.8 s, `API` and `GPI` in the CPU line.

Before F1 the console stopped at the sixteenth byte of userland, and the
run ended at the test driver's limit of 870 s. Before F2, with N29 in, the
kernel panicked in `aplsmc` (above).

P2 (machine images, `cargo test -p vmlab-hv-vmm --lib apple`, 46 passed):

- N29: `apple::tests::p2_z22::an_access_where_the_m1_maps_nothing_raises_an_serror_with_the_l2_error_registers`
  (a T3 address reads 0 with no SError; an address outside `/arm-io` and RAM
  reads 0, the SError arrives at EL2 at offset 0x180 with `ESR_EL2`
  `0xbf000000` and `ELR_EL2` after the load, the three registers as above,
  and the fault bits clear on a write of 1), and
  `without_the_serror_bit_the_fault_is_recorded_and_nothing_is_raised`.
- N28: `a_wfi_that_powers_the_core_down_without_retention_wakes_at_the_reset_address`
  (the core wakes at its RVBAR at EL2 with DAIF `0xf`, its registers and
  `CYC_OVRD` at reset; with the retention on, the state is kept).
- N30: `apple::cpu::tests::p2::pointer_authentication_signs_and_checks_a_pointer_on_both_core_types`
  (PACIA and AUTIA under a key written as registers: the signed pointer
  authenticates back, and under the wrong modifier the check fails with
  the error code in bits 62:61).

The device tests (`cargo test -p vmlab-hv-devices --lib apple`, 102
passed) hold F1's test
`uart::tests::a_crossing_is_not_lost_to_a_clear_written_after_a_refill` and
F2's order in the RTKit, ASC and ANS boots.

Fedora, the guest of Z16 whose kernel signs with pointer authentication
(`s1_apple_acceptance.rs`, the line with `paca pacg` since this card), at
commit `a8b256af2`, on the disk that `asahi-fedora.sh` wrote for card
1517's gate (the same pinned package, m1n1, tree and U-Boot; copied, not
rebuilt), with the release `vmlab-hv` of the branch and of the base:

- RO7 10 and P6, the feature line of all 8 CPUs with `paca pacg`, holds in
  each of the five runs of the branch that reached it (two with QARMA5,
  three with F3). With the earlier items it is all that this card changed
  in the test.
- No run passed the whole test, on the branch or on the base. In both,
  the agent loses output on its serial port: the `dmesg` of P6 came back
  with a gap (333 lines, nothing from the first second to 48 s) and the
  test missed a probe line of the NVMe or of the SMC (base: 2 runs of 2;
  branch with F3: 2 of 3), or an exec never answered (branch: 3 runs, two
  at the 256 MiB file of RO7 8, one after RO7 1; the guest idle where
  it was measured). That is F9 of Z16-REPORT.md, open, more frequent now than in its
  8 runs. N28 and N29 never acted in these runs (no line of theirs in the
  log), and F1 and F2 do not touch the receive path of the port.

## Speed

Fedora, from the start of the process to agent ready, 8 vCPUs, unpinned,
the base and the branch interleaved (`ready` of the test's output). The
bench pin of #1205 gives the machine four host CPUs for its eight vCPUs,
and under it neither the base nor the branch reached agent ready in 15
minutes, so these runs are not pinned; helios's load average was 11 to 16.

| Build | Agent ready, each run | Median |
|---|---|---|
| base `44d33bb5e` | 79.5, 73.7, 87.0 s (earlier: 75.8, 83.1 s) | 79.5 s |
| branch with QARMA5 (`30417ca16`) | 159.8, 146.9, 172.3 s | 159.8 s |
| branch with F3 (`a8b256af2`) | 91.3, 106.4, 97.4 s (earlier: 91.3, 91.8, 93.8 s) | 97.4 s |
| F3's place, the cheapest keyed mix (an experiment, not committed) | 101.9 s | |

F3 takes back most of what QARMA5 cost. What remains, about a fifth, is
the instructions themselves: before N30 the hint forms (`PACIASP`,
`AUTIASP`) were NOPs, and now each calls the ordered helper `PAUTH`, which
the experiment with the cheapest function shows to cost as much as F3's
multiplications. Lifting the hint forms inline is work on the core, not on
this machine (open, below).

The boot without pointer authentication in its kernel:

The bench pin of #1205: `taskset -c 14-15,30-31`, P7's `linux16k.macho`
on `apple-m1` from the start of the process to `asahi init: shell` on the
serial port, release builds, five rounds each, interleaved, on helios at a
load average of 7 to 12 from other work. The base is `44d33bb5e` (`next` at
the start of the card), the branch `492ec0a38`.

| vCPUs | base, median (runs) | branch, median (runs) |
|---|---|---|
| 1 | 2.08 s (2.06 to 2.09) | 2.08 s (2.05 to 2.09) |
| 8 | 6.83 s (6.49 to 7.29) | 6.77 s (6.52 to 7.66) |

No change past the noise: the SError line is one more atomic swap where
the core already reads its lines, the wait hook runs only in a `WFI` that
stops, and the check of an unmapped address only on an access that no
device decodes.

## Shared interfaces changed

- `vmlab-hv-tcg-aarch64`: `helpers::pauth::PacFunction::FoldedMultiply`
  and `folded_multiply` (F3); `sysreg::IdField::or_shift` (a second field
  that also grants a feature); `State::serror`; `exception::Interrupt::SError`
  and `SERROR_SYNDROME`; `exec::Lines::serror`.
- `vmlab-hv-vmm`: `vcpu::emulated::WaitHook`, `EmulatedVcpu::set_wait_hook`
  and `core_lines`, `vcpu::emulated::current()`; `virt::Virt::start_state`
  is `pub(crate)`; `SavedCpu::serror` (serde default); in `apple/cpu.rs`
  the methods of `Cores` for the error registers and the deep `WFI`.
- `vmlab-hv-devices`: the state of `S5lUart` gains `tx_owed` (serde
  default); the RTKit power-up order (F2).

## Open

- N28 and N29 keep the mark D: neither guest of the phase turns the
  retention off or touches unmapped space once F2 is in.
- The PAC instructions cost a helper call each (Speed): a Fedora boot to
  agent ready is about a fifth longer than at the base. Lifting the hint
  forms inline would take most of it back.
- Z16's F9, the agent's lost output on the serial port, keeps the Fedora
  test from passing on the base and on the branch alike.
- A snapshot of an `apple-m1` machine from before this card has no rows for
  the pointer authentication keys; they restore as 0, which is the value a
  guest that never used them had.
