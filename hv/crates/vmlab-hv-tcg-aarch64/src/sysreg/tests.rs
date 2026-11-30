//! The tests of the register table. Every row is run through `MRS` and
//! `MSR` on the interpreter loop, at EL1 and at EL0, and compared with what
//! QEMU's `cortex-a53` answered to the probe
//! (`tests/qemu-cortex-a53-sysregs.txt`).

use super::*;
use crate::generated::sysreg::SYSREGS;
use crate::oracle::probe::{self, Answer, Bench, Probe};
use crate::timer::Clock;
use std::collections::BTreeSet;

/// The 101 registers that the four template boots touch (DESIGN.md, "System
/// registers the templates touch").
const MEASURED: &str = "AIDR_EL1 CLIDR_EL1 CNTFRQ_EL0 CNTKCTL_EL1 CNTVCT_EL0 CNTV_CTL_EL0 \
    CNTV_CVAL_EL0 CONTEXTIDR_EL1 CPACR_EL1 CTR_EL0 CurrentEL DAIF \
    DBGBCR0_EL1 DBGBCR1_EL1 DBGBCR2_EL1 DBGBCR3_EL1 DBGBCR4_EL1 DBGBCR5_EL1 \
    DBGBVR0_EL1 DBGBVR1_EL1 DBGBVR2_EL1 DBGBVR3_EL1 DBGBVR4_EL1 DBGBVR5_EL1 \
    DBGWCR0_EL1 DBGWCR1_EL1 DBGWCR2_EL1 DBGWCR3_EL1 \
    DBGWVR0_EL1 DBGWVR1_EL1 DBGWVR2_EL1 DBGWVR3_EL1 DCZID_EL0 \
    ELR_EL1 ESR_EL1 FAR_EL1 FPCR FPSR ID_AA64DFR0_EL1 ID_AA64DFR1_EL1 \
    ID_AA64FPFR0_EL1 ID_AA64ISAR0_EL1 ID_AA64ISAR1_EL1 ID_AA64ISAR2_EL1 ID_AA64ISAR3_EL1 \
    ID_AA64MMFR0_EL1 ID_AA64MMFR1_EL1 ID_AA64MMFR2_EL1 ID_AA64MMFR3_EL1 ID_AA64MMFR4_EL1 \
    ID_AA64PFR0_EL1 ID_AA64PFR1_EL1 ID_AA64PFR2_EL1 \
    ID_AA64SMFR0_EL1 ID_AA64ZFR0_EL1 ID_DFR0_EL1 ID_DFR1_EL1 \
    ID_ISAR0_EL1 ID_ISAR1_EL1 ID_ISAR2_EL1 ID_ISAR3_EL1 ID_ISAR4_EL1 ID_ISAR5_EL1 ID_ISAR6_EL1 \
    ID_MMFR0_EL1 ID_MMFR1_EL1 ID_MMFR2_EL1 ID_MMFR3_EL1 ID_MMFR4_EL1 ID_MMFR5_EL1 \
    ID_PFR0_EL1 ID_PFR1_EL1 ID_PFR2_EL1 MAIR_EL1 MDSCR_EL1 MIDR_EL1 MPIDR_EL1 \
    MVFR0_EL1 MVFR1_EL1 MVFR2_EL1 NZCV OSDLR_EL1 OSLAR_EL1 PMCEID0_EL0 PMCEID1_EL0 \
    PMCNTENCLR_EL0 PMCR_EL0 PMINTENCLR_EL1 PMOVSCLR_EL0 PMUSERENR_EL0 \
    REVIDR_EL1 SCTLR_EL1 SPSR_EL1 SP_EL0 TCR_EL1 TPIDRRO_EL0 TPIDR_EL0 \
    TPIDR_EL1 TTBR0_EL1 TTBR1_EL1 VBAR_EL1";

#[test]
fn every_row_has_the_name_and_the_encoding_of_the_llvm_tables() {
    let mut names = BTreeSet::new();
    let mut encodings = BTreeSet::new();
    for row in ROWS {
        assert!(names.insert(row.name), "{} is there twice", row.name);
        assert!(
            encodings.insert(row.encoding),
            "{:#x} is there twice",
            row.encoding
        );
        if row.name == ID_RESERVED {
            continue;
        }
        let found = SYSREGS
            .iter()
            .find(|register| register.name == row.name)
            .unwrap_or_else(|| panic!("LLVM has no register {}", row.name));
        assert_eq!(found.encoding, row.encoding, "{}", row.name);
        assert_eq!(find(row.encoding), Some(index(row.name)), "{}", row.name);
        // A register that LLVM calls read-only or write-only is one here.
        let writes = matches!(row.el1, Rw::Rw | Rw::Wo);
        let reads = matches!(row.el1, Rw::Rw | Rw::Ro);
        if !matches!(row.kind, Kind::Absent(_)) {
            assert!(
                !writes || found.writeable || row.name == "DBGDTRRX_EL0",
                "{}",
                row.name
            );
            assert!(!reads || found.readable, "{}", row.name);
        }
        // A stored word that nothing can write and nothing resets is zero.
        assert!(row.mask != 0 || row.kind != Kind::Stored || row.el1 != Rw::Wo);
    }
    assert_eq!(position("NO_SUCH_REGISTER"), COUNT);
    assert_eq!(encoding(3, 3, 14, 0, 2), 0xdf02);
    assert_eq!(name(0xdf02), "CNTVCT_EL0");
    assert_eq!(name(0xc780), "S3_0_C15_C0_0");
    // The unallocated ID space reads as zero, and nothing else is made up.
    assert_eq!(find(0xc01b), Some(reg::ID_RESERVED));
    assert_eq!(find(0xc03f), Some(reg::ID_RESERVED));
    assert_eq!(find(0xc007), None);
    assert_eq!(find(0xc040), None);
    assert_eq!(find(0x4000), None);
}

#[test]
fn each_of_the_101_measured_registers_has_a_row_and_answers_at_el1() {
    let names: Vec<&str> = MEASURED.split_whitespace().collect();
    assert_eq!(names.len(), 101);
    assert_eq!(names.iter().collect::<BTreeSet<_>>().len(), 101);
    let mut bench = Bench::new(&V8_0, false, true);
    let (mut read, mut written, mut absent) = (0, 0, 0);
    for name in names {
        let at = position(name);
        assert!(at < COUNT, "{name} has no row");
        let row = &ROWS[at];
        bench.fresh();
        if matches!(row.kind, Kind::Absent(_)) {
            // The PMU registers: undefined, and named in the log of the CPU.
            assert_eq!(
                bench.mrs(row.encoding),
                Answer::Fault(0x0200_0000),
                "{name}"
            );
            assert_eq!(
                bench.msr(row.encoding, 0),
                Answer::Fault(0x0200_0000),
                "{name}"
            );
            assert!(name.starts_with("PM"), "{name}");
            absent += 1;
            continue;
        }
        if row.el1.allows(false) {
            let value = bench.mrs(row.encoding);
            assert!(matches!(value, Answer::Ran(_)), "{name}: {value:?}");
            read += 1;
        } else {
            assert_eq!(
                bench.mrs(row.encoding),
                Answer::Fault(0x0200_0000),
                "{name}"
            );
        }
        if row.el1.allows(true) {
            // Never SCTLR_EL1.M: the test has no translation tables.
            let wrote = bench.msr(row.encoding, 0x5555_5555_5555_5554);
            assert!(matches!(wrote, Answer::Ran(_)), "{name}: {wrote:?}");
            written += 1;
        } else {
            assert_eq!(
                bench.msr(row.encoding, 0),
                Answer::Fault(0x0200_0000),
                "{name}"
            );
        }
    }
    assert_eq!((read, written, absent), (93, 47, 7));
    // The seven are in the log, each as a read and as a write.
    assert_eq!(bench.cpu.unknown.len(), 14);
}

/// The probe file of QEMU's `cortex-a53`.
fn probe() -> Probe {
    probe_of(include_str!("../../tests/qemu-cortex-a53-sysregs.txt"))
}

/// The file of a probe of `just tcg-a64-sysprobe`, by encoding.
fn probe_of(text: &str) -> Probe {
    probe::parse(text)
}

/// The names of the encodings where our CPU as `model` answers something
/// else than the probe file of `cortex-a53` says.
fn differences(model: &'static CpuModel) -> BTreeSet<String> {
    differences_from(&probe(), model)
}

/// The names of the encodings where `model` answers something else than
/// the probe `probe`.
fn differences_from(probe: &Probe, model: &'static CpuModel) -> BTreeSet<String> {
    assert!(probe.len() > 150);
    probe::difference_names(model, &[], probe, &|_| None)
}

#[test]
fn the_table_is_what_qemu_answers_outside_the_allow_list() {
    let allowed: BTreeSet<String> = QEMU_DIFFERENCES
        .iter()
        .map(|difference| difference.name.to_string())
        .collect();
    assert_eq!(
        allowed.len(),
        QEMU_DIFFERENCES.len(),
        "a name is there twice"
    );
    assert_eq!(differences(&V8_0), allowed);
    // The value that the allow-list gives for QEMU is the value of the probe.
    let probe = probe();
    for difference in QEMU_DIFFERENCES {
        let (_, columns) = probe
            .values()
            .find(|(name, _)| name == difference.name)
            .unwrap_or_else(|| panic!("the probe has no {}", difference.name));
        let expected = match difference.qemu {
            Some(value) => format!("{value:x}"),
            None => "u".into(),
        };
        assert_eq!(columns["el1r"], expected, "{}", difference.name);
        assert!(!difference.why.is_empty());
    }
}

#[test]
fn as_qemus_cpu_only_the_registers_that_we_leave_out_differ() {
    // The model of the lockstep: the ID values of the allow-list are back.
    let missing: BTreeSet<String> = QEMU_DIFFERENCES
        .iter()
        .filter(|difference| {
            let at = position(difference.name);
            at == COUNT || matches!(ROWS[at].kind, Kind::Absent(_))
        })
        .map(|difference| difference.name.to_string())
        .collect();
    assert_eq!(differences(&QEMU_CORTEX_A53), missing);
    assert_eq!(missing.len(), 37);
    // Every reset of the model is a row, and differs from the table.
    for (name, value) in QEMU_CORTEX_A53.resets {
        assert_ne!(ROWS[index(name)].reset, *value, "{name}");
    }
    assert!(V8_0.resets.is_empty());
}

#[test]
fn the_3d_cpu_says_what_it_is_in_its_id_registers() {
    let mut bench = Bench::new(&V8_0, false, false);
    let mut value = |name: &str| match bench.named(name) {
        Answer::Ran(value) => value,
        other => panic!("{name}: {other:?}"),
    };
    // EL0 and EL1 in AArch64 only, no EL2, no EL3, FP and AdvSIMD.
    let pfr0 = value("ID_AA64PFR0_EL1");
    assert_eq!(pfr0 & 0xffff, 0x0011);
    assert_eq!((pfr0 >> 16) & 0xff, 0);
    // AES with PMULL, SHA1, SHA2 and CRC32, and nothing of a later version.
    let isar0 = value("ID_AA64ISAR0_EL1");
    assert_eq!(
        (
            (isar0 >> 4) & 15,
            (isar0 >> 8) & 15,
            (isar0 >> 12) & 15,
            (isar0 >> 16) & 15
        ),
        (2, 1, 1, 1)
    );
    assert_eq!(isar0 >> 20, 0);
    assert_eq!(value("ID_AA64ISAR1_EL1"), 0);
    // No PMU, six breakpoints and four watchpoints.
    let dfr0 = value("ID_AA64DFR0_EL1");
    assert_eq!((dfr0 >> 8) & 15, 0);
    assert_eq!(((dfr0 >> 12) & 15, (dfr0 >> 20) & 15), (5, 3));
    // The 4K granule and no other.
    let mmfr0 = value("ID_AA64MMFR0_EL1");
    assert_eq!(
        ((mmfr0 >> 28) & 15, (mmfr0 >> 24) & 15, (mmfr0 >> 20) & 15),
        (0, 15, 0)
    );
    // No AArch32, and nothing of v8.1 or later, SVE or SME.
    for name in [
        "ID_PFR0_EL1",
        "ID_ISAR5_EL1",
        "MVFR0_EL1",
        "ID_AA64MMFR1_EL1",
        "ID_AA64MMFR2_EL1",
        "ID_AA64PFR1_EL1",
        "ID_AA64ZFR0_EL1",
        "ID_AA64SMFR0_EL1",
    ] {
        assert_eq!(value(name), 0, "{name}");
    }
    assert_eq!(value("MIDR_EL1") >> 24, 0);
    assert_eq!(value("MPIDR_EL1"), 0x8000_0000);
    assert_eq!(value("CTR_EL0"), 0x8444_8004);
}

#[test]
fn a_write_changes_the_bits_of_the_mask_and_no_other() {
    let mut bench = Bench::new(&V8_0, false, true);
    for (name, wrote, read) in [
        ("VBAR_EL1", u64::MAX, !0x1fu64),
        ("DBGWVR2_EL1", u64::MAX, !3),
        ("CSSELR_EL1", u64::MAX, 15),
        ("OSDLR_EL1", u64::MAX, 1),
        ("SCTLR_EL1", !1, 0xf3ff_f01f_ffff_fffe),
        ("ACTLR_EL1", u64::MAX, 0),
        ("AMAIR_EL1", u64::MAX, 0),
        ("NZCV", u64::MAX, 0xf000_0000),
        ("DAIF", u64::MAX, 0x3c0),
        ("SPSel", u64::MAX, 1),
        ("FPCR", u64::MAX, 0x07f7_0000),
        ("FPSR", u64::MAX, 0xf800_009f),
        ("TPIDR_EL1", 0x1234_5678_9abc_def0, 0x1234_5678_9abc_def0),
        ("ESR_EL1", u64::MAX, u64::MAX),
        // The byte address select of a breakpoint is two pairs of bits.
        ("DBGBCR4_EL1", 0x09cd_3d80_2145_756a, 0x09cd_3d80_2145_746a),
        ("DBGBCR0_EL1", 0x0a0, 0x1e0),
        ("DBGBCR5_EL1", 0x140, 0),
    ] {
        bench.fresh();
        assert!(matches!(bench.set(name, wrote), Answer::Ran(_)), "{name}");
        assert_eq!(bench.named(name), Answer::Ran(read), "{name}");
    }
    // FPCR and FPSR are the register slots that the FP helpers use.
    bench.fresh();
    bench.set("FPCR", 3 << 22);
    assert_eq!(bench.cpu.state.fpcr(), 3 << 22);
    bench.cpu.state.set_fpsr(0x1f);
    assert_eq!(bench.named("FPSR"), Answer::Ran(0x1f));
    // NZCV is the four flag slots.
    bench.set("NZCV", 0x6000_0000);
    assert_eq!(bench.cpu.state.nzcv(), 0b0110);
    // X31 is the zero register for MSR, and MRS to it reads and drops.
    bench.cpu.state.set_nzcv(0xf);
    let msr_xzr = 0xd500_0000 | u32::from(ROWS[index("NZCV")].encoding) << 5 | 31;
    assert_eq!(bench.run(msr_xzr, 7), Answer::Ran(7));
    assert_eq!(bench.cpu.state.nzcv(), 0);
    let mrs_xzr = 0xd520_0000 | u32::from(ROWS[index("TPIDR_EL1")].encoding) << 5 | 31;
    assert_eq!(bench.run(mrs_xzr, 7), Answer::Ran(7));
}

#[test]
fn the_special_registers() {
    let mut bench = Bench::new(&V8_0, false, false);
    assert_eq!(bench.named("CurrentEL"), Answer::Ran(4));
    assert_eq!(bench.named("SPSel"), Answer::Ran(1));
    assert_eq!(bench.named("DAIF"), Answer::Ran(0x3c0));
    // SP_EL0 is a register while SP_EL1 is the stack pointer, and only then.
    bench.cpu.state.slots[crate::state::slot::SP_EL0] = 0x1000;
    assert_eq!(bench.named("SP_EL0"), Answer::Ran(0x1000));
    bench.set("SP_EL0", 0x2000);
    assert_eq!(bench.cpu.state.slots[crate::state::slot::SP_EL0], 0x2000);
    bench.set("SPSel", 0);
    assert_eq!(bench.cpu.state.sp(), 0x2000);
    assert_eq!(bench.named("SP_EL0"), Answer::Fault(0x0200_0000));
    // The cache that CSSELR_EL1 selects.
    bench.fresh();
    assert_eq!(bench.named("CCSIDR_EL1"), Answer::Ran(0x700f_e01a));
    let text = include_str!("../../tests/qemu-cortex-a53-sysregs.txt");
    let mut caches = 0;
    for line in text.lines().filter(|line| line.starts_with("ccsidr")) {
        let mut parts = line.split_whitespace().skip(1);
        let mut field = |key: &str| {
            let value = parts
                .next()
                .and_then(|part| part.strip_prefix(key))
                .unwrap();
            u64::from_str_radix(value, 16).unwrap()
        };
        let (select, value) = (field("select="), field("value="));
        bench.set("CSSELR_EL1", select);
        assert_eq!(bench.named("CCSIDR_EL1"), Answer::Ran(value), "{line}");
        caches += 1;
    }
    assert_eq!(caches, 16);
    // The OS lock: OSLAR_EL1 is write-only and shows in OSLSR_EL1.OSLK.
    assert_eq!(bench.named("OSLSR_EL1"), Answer::Ran(0xa));
    assert_eq!(bench.named("OSLAR_EL1"), Answer::Fault(0x0200_0000));
    bench.set("OSLAR_EL1", 0);
    assert_eq!(bench.named("OSLSR_EL1"), Answer::Ran(0x8));
    bench.set("OSLAR_EL1", 0xffff_ffff_ffff_ffff);
    assert_eq!(bench.named("OSLSR_EL1"), Answer::Ran(0xa));
    // The claim tags: one register sets them, the other clears and shows them.
    assert_eq!(bench.named("DBGCLAIMSET_EL1"), Answer::Ran(0xff));
    assert_eq!(bench.named("DBGCLAIMCLR_EL1"), Answer::Ran(0));
    bench.set("DBGCLAIMSET_EL1", 0xffff_ff0f);
    assert_eq!(bench.named("DBGCLAIMCLR_EL1"), Answer::Ran(0x0f));
    assert_eq!(bench.named("DBGCLAIMSET_EL1"), Answer::Ran(0xff));
    bench.set("DBGCLAIMCLR_EL1", 0x05);
    assert_eq!(bench.named("DBGCLAIMCLR_EL1"), Answer::Ran(0x0a));
    // ISR_EL1 shows the two lines.
    assert_eq!(bench.named("ISR_EL1"), Answer::Ran(0));
    bench.cpu.irq = true;
    assert_eq!(bench.named("ISR_EL1"), Answer::Ran(0x80));
    bench.cpu.fiq = true;
    assert_eq!(bench.named("ISR_EL1"), Answer::Ran(0xc0));
    // DCZID_EL0: 64 bytes, and DC ZVA is prohibited at EL0 until
    // SCTLR_EL1.DZE allows it.
    assert_eq!(bench.named("DCZID_EL0"), Answer::Ran(4));
    let mut user = Bench::new(&V8_0, true, false);
    assert_eq!(user.named("DCZID_EL0"), Answer::Ran(0x14));
    user.cpu.state.system.regs[reg::SCTLR_EL1] |= sctlr::DZE;
    assert_eq!(user.named("DCZID_EL0"), Answer::Ran(4));
}

#[test]
fn the_timer_registers_read_the_counter_of_the_clock() {
    let mut bench = Bench::new(&V8_0, false, false);
    bench.cpu.clock = Clock::Manual(1000);
    assert_eq!(bench.named("CNTFRQ_EL0"), Answer::Ran(62_500_000));
    assert_eq!(bench.named("CNTVCT_EL0"), Answer::Ran(1000));
    assert_eq!(bench.named("CNTPCT_EL0"), Answer::Ran(1000));
    for (control, compare, value, which) in [
        ("CNTV_CTL_EL0", "CNTV_CVAL_EL0", "CNTV_TVAL_EL0", 1),
        ("CNTP_CTL_EL0", "CNTP_CVAL_EL0", "CNTP_TVAL_EL0", 0),
    ] {
        bench.set(value, 500);
        assert_eq!(bench.named(compare), Answer::Ran(1500));
        assert_eq!(bench.named(value), Answer::Ran(500));
        bench.set(control, 0xffff_ffff_ffff_fff1);
        assert_eq!(bench.named(control), Answer::Ran(1));
        bench.cpu.clock = Clock::Manual(1600);
        // ISTATUS is computed, and the timer value went below zero.
        assert_eq!(bench.named(control), Answer::Ran(5));
        assert_eq!(bench.named(value), Answer::Ran(0xffff_ff9c));
        assert!(bench.cpu.state.system.timers[which].line(1600));
        bench.set(compare, u64::MAX);
        assert_eq!(bench.named(control), Answer::Ran(1));
        bench.cpu.clock = Clock::Manual(1000);
    }
    // The other timer was not touched by the first pass of the loop.
    assert_eq!(bench.cpu.state.system.timers[1].compare, u64::MAX);
}

#[test]
fn el0_reaches_what_el1_opens() {
    // Each gate: the register, the row that holds the control bit, the bit,
    // and the syndrome of the read while the gate is closed.
    let gates: [(&str, usize, u64, u64); 9] = [
        ("DAIF", reg::SCTLR_EL1, sctlr::UMA, 0x6232_d005),
        ("CTR_EL0", reg::SCTLR_EL1, sctlr::UCT, 0x6232_c001),
        ("CNTPCT_EL0", reg::CNTKCTL_EL1, 1, 0x6232_f801),
        ("CNTVCT_EL0", reg::CNTKCTL_EL1, 2, 0x6234_f801),
        ("CNTFRQ_EL0", reg::CNTKCTL_EL1, 1, 0x6230_f801),
        ("CNTFRQ_EL0", reg::CNTKCTL_EL1, 2, 0x6230_f801),
        ("CNTV_CTL_EL0", reg::CNTKCTL_EL1, 1 << 8, 0x6232_f807),
        ("CNTP_CVAL_EL0", reg::CNTKCTL_EL1, 1 << 9, 0x6234_f805),
        ("CNTP_TVAL_EL0", reg::CNTKCTL_EL1, 1 << 9, 0x6230_f805),
    ];
    for (name, control, bit, syndrome) in gates {
        let mut bench = Bench::new(&V8_0, true, false);
        assert_eq!(bench.named(name), Answer::Fault(syndrome), "{name}");
        // Every other bit of the control register leaves the gate closed.
        // But SCTLR_EL1.M: the test has no translation tables.
        let keep = if control == reg::SCTLR_EL1 {
            !sctlr::M
        } else {
            u64::MAX
        };
        bench.cpu.state.system.regs[control] = !bit & ROWS[control].mask & keep;
        if name != "CNTFRQ_EL0" {
            assert_eq!(bench.named(name), Answer::Fault(syndrome), "{name}");
        }
        bench.cpu.state.system.regs[control] = bit;
        assert!(matches!(bench.named(name), Answer::Ran(_)), "{name}");
    }
    // A write through an open gate, and the syndrome of a closed one: the
    // direction bit is clear and Rt is in the bits 9 to 5.
    let mut bench = Bench::new(&V8_0, true, false);
    let daif = ROWS[index("DAIF")].encoding;
    assert_eq!(bench.msr(daif, 0), Answer::Fault(0x6232_d004));
    assert_eq!(
        bench.run(0xd500_0000 | u32::from(daif) << 5 | 9, 0),
        Answer::Fault(0x6232_d124)
    );
    bench.cpu.state.system.regs[reg::SCTLR_EL1] |= sctlr::UMA;
    assert_eq!(bench.msr(daif, 0x40), Answer::Ran(0x40));
    assert_eq!(bench.cpu.state.daif, 1);
    // The debug channel closes when MDSCR_EL1.TDCC is set.
    assert_eq!(bench.named("MDCCSR_EL0"), Answer::Ran(0));
    bench.cpu.state.system.regs[reg::MDSCR_EL1] = 1 << 12;
    assert_eq!(bench.named("MDCCSR_EL0"), Answer::Fault(0x6220_c003));
    // What EL0 has without a gate, and what it never has.
    assert!(matches!(bench.set("TPIDR_EL0", 5), Answer::Ran(_)));
    assert_eq!(bench.named("TPIDR_EL0"), Answer::Ran(5));
    assert_eq!(bench.named("TPIDRRO_EL0"), Answer::Ran(0));
    assert_eq!(bench.set("TPIDRRO_EL0", 5), Answer::Fault(0x0200_0000));
    assert_eq!(bench.set("CNTFRQ_EL0", 5), Answer::Fault(0x0200_0000));
    for name in [
        "SCTLR_EL1",
        "MIDR_EL1",
        "TPIDR_EL1",
        "CurrentEL",
        "SPSel",
        "ELR_EL1",
    ] {
        assert_eq!(bench.named(name), Answer::Fault(0x0200_0000), "{name}");
    }
    // FPCR and FPSR trap as FP does, at both levels.
    assert_eq!(bench.named("FPCR"), Answer::Fault(0x1fe0_0000));
    let mut kernel = Bench::new(&V8_0, false, false);
    assert_eq!(kernel.set("FPSR", 0), Answer::Fault(0x1fe0_0000));
    let mut enabled = Bench::new(&V8_0, true, true);
    assert_eq!(enabled.named("FPCR"), Answer::Ran(0));
}

#[test]
fn the_pstate_forms_of_msr() {
    // msr daifclr, #imm is d50340ff | imm << 8, daifset d50340df, spsel d50040bf.
    let (daifset, daifclr, spsel) = (0xd503_40dfu32, 0xd503_40ffu32, 0xd500_40bfu32);
    let mut bench = Bench::new(&V8_0, false, false);
    assert_eq!(bench.run(daifclr | 0x3 << 8, 0), Answer::Ran(0));
    assert_eq!(bench.cpu.state.daif, 0b1100);
    assert_eq!(bench.run(daifset | 0x1 << 8, 0), Answer::Ran(0));
    assert_eq!(bench.cpu.state.daif, 0b1101);
    assert_eq!(bench.run(spsel, 0), Answer::Ran(0));
    assert!(!bench.cpu.state.context.sp_sel);
    assert_eq!(bench.run(spsel | 1 << 8, 0), Answer::Ran(0));
    assert!(bench.cpu.state.context.sp_sel);
    // At EL0 SPSel is undefined, and DAIF is behind SCTLR_EL1.UMA.
    let mut user = Bench::new(&V8_0, true, false);
    assert_eq!(user.run(spsel, 0), Answer::Fault(0x0200_0000));
    assert_eq!(user.run(daifclr | 0xf << 8, 0), Answer::Fault(0x6207_d3fe));
    assert_eq!(user.run(daifset | 0x2 << 8, 0), Answer::Fault(0x6207_93e4));
    user.cpu.state.system.regs[reg::SCTLR_EL1] |= sctlr::UMA;
    assert_eq!(user.run(daifclr | 0xf << 8, 0), Answer::Ran(0));
    assert_eq!(user.cpu.state.daif, 0);
}

#[test]
fn the_cortex_a72_is_qemus_outside_what_the_emulator_leaves_out() {
    // Phase raspi RK1 and RK2: the identity of QEMU's `cortex-a72`, and
    // every difference one that the 3d CPU has against QEMU's cortex-a53.
    let text = include_str!("../../tests/qemu-cortex-a72-sysregs.txt");
    let found = differences_from(&probe_of(text), &CORTEX_A72);
    let allowed: BTreeSet<String> = QEMU_DIFFERENCES
        .iter()
        .map(|difference| difference.name.to_string())
        .collect();
    assert!(
        found.is_subset(&allowed),
        "{:?}",
        found.difference(&allowed).collect::<Vec<_>>()
    );
    for name in ["MIDR_EL1", "REVIDR_EL1", "AIDR_EL1", "CTR_EL0", "CLIDR_EL1"] {
        assert!(!found.contains(name), "{name}");
    }
    for line in text.lines().filter(|line| line.starts_with("ccsidr")) {
        let field = |key: &str| {
            let value = line
                .split_whitespace()
                .find_map(|part| part.strip_prefix(key))
                .unwrap();
            u64::from_str_radix(value, 16).unwrap()
        };
        let select = field("select=") as usize;
        assert_eq!(CORTEX_A72.ccsidr[select], field("value="), "{line}");
    }
    // The model of the lockstep has the ID values of QEMU's.
    let probe = probe_of(text);
    for (name, value) in QEMU_CORTEX_A72.resets {
        let (_, columns) = probe
            .values()
            .find(|(probed, _)| probed == name)
            .unwrap_or_else(|| panic!("the probe has no {name}"));
        assert_eq!(columns["el1r"], format!("{value:x}"), "{name}");
    }
    let a72 = System::reset(&CORTEX_A72);
    assert_eq!(a72.regs[index("MIDR_EL1")], 0x410f_d083);
    // 44 bits of physical address, as the A72's.
    assert_eq!(a72.regs[index("ID_AA64MMFR0_EL1")] & 0xff, 0x24);
    // No EL2, no EL3, no AArch32, no PMU (RK2).
    assert_eq!(a72.regs[index("ID_AA64PFR0_EL1")], 0x11);
    assert_eq!(a72.regs[index("ID_AA64DFR0_EL1")] >> 8 & 0xf, 0);
}

#[test]
fn the_cortex_a76_is_qemus_outside_what_the_emulator_leaves_out() {
    // Phase raspi RK1, RK2 and RK4 (card RC14): every row where our
    // `cortex-a76` answers otherwise than QEMU's is in `A76_DIFFERENCES`,
    // and every entry there is a difference with the value of the probe.
    let text = include_str!("../../tests/qemu-cortex-a76-sysregs.txt");
    let probe = probe_of(text);
    let found = differences_from(&probe, &CORTEX_A76);
    let allowed: BTreeSet<String> = A76_DIFFERENCES
        .iter()
        .map(|difference| difference.name.to_string())
        .collect();
    assert_eq!(
        allowed.len(),
        A76_DIFFERENCES.len(),
        "a name is there twice"
    );
    assert_eq!(found, allowed);
    for difference in A76_DIFFERENCES {
        let (_, columns) = probe
            .values()
            .find(|(name, _)| name == difference.name)
            .unwrap_or_else(|| panic!("the probe has no {}", difference.name));
        let expected = match difference.qemu {
            Some(value) => format!("{value:x}"),
            None => "u".into(),
        };
        assert_eq!(columns["el1r"], expected, "{}", difference.name);
        assert!(!difference.why.is_empty());
    }
    for line in text.lines().filter(|line| line.starts_with("ccsidr")) {
        let field = |key: &str| {
            let value = line
                .split_whitespace()
                .find_map(|part| part.strip_prefix(key))
                .unwrap();
            u64::from_str_radix(value, 16).unwrap()
        };
        let select = field("select=") as usize;
        assert_eq!(CORTEX_A76.ccsidr[select], field("value="), "{line}");
    }
    let a76 = System::reset(&CORTEX_A76);
    assert_eq!(a76.regs[index("MIDR_EL1")], 0x414f_d0b1);
    // No EL2, no EL3, no AArch32, no PMU (RK2).
    assert_eq!(a76.regs[index("ID_AA64PFR0_EL1")] & 0xffff, 0x11);
    assert_eq!(a76.regs[index("ID_AA64DFR0_EL1")] >> 8 & 0xf, 0);
    // RK4: the 16K granule of `kernel_2712.img`, and the sets that the Pi 5
    // reports to Linux: atomics, fphp and asimdhp, asimdrdm, lrcpc, dcpop,
    // asimddp.
    assert_eq!(a76.regs[index("ID_AA64MMFR0_EL1")] >> 20 & 0xf, 1);
    for set in [
        Features::SET_LSE,
        Features::SET_FP16,
        Features::SET_RDM,
        Features::SET_RCPC,
        Features::SET_DOTPROD,
    ] {
        assert!(CORTEX_A76.features.contains(set));
    }
    assert!(CORTEX_A76.extensions.contains(Extensions::DPB));
    // A set of `vmlab-v8.5` that the A76 lacks.
    assert!(!CORTEX_A76.features.contains(Features::SET_SHA3));
}

#[test]
fn the_cortex_a53_is_qemus_outside_what_the_emulator_leaves_out() {
    // Phase raspi RK1 and RK2 for group B1: the identity of QEMU's
    // `cortex-a53`, and every other difference one of the allow-list.
    let found = differences(&CORTEX_A53);
    let allowed: BTreeSet<String> = QEMU_DIFFERENCES
        .iter()
        .map(|difference| difference.name.to_string())
        .collect();
    assert!(
        found.is_subset(&allowed),
        "{:?}",
        found.difference(&allowed).collect::<Vec<_>>()
    );
    for name in ["MIDR_EL1", "REVIDR_EL1", "AIDR_EL1", "CTR_EL0", "CLIDR_EL1"] {
        assert!(!found.contains(name), "{name}");
    }
    let a53 = System::reset(&CORTEX_A53);
    assert_eq!(a53.regs[index("MIDR_EL1")], 0x410f_d034);
    // 40 bits of physical address, as the A53's.
    assert_eq!(a53.regs[index("ID_AA64MMFR0_EL1")] & 0xf, 2);
    // No EL2, no EL3, no AArch32, no PMU (RK2).
    assert_eq!(a53.regs[index("ID_AA64PFR0_EL1")], 0x11);
    assert_eq!(a53.regs[index("ID_AA64DFR0_EL1")] >> 8 & 0xf, 0);
}

/// The registers of QEMU's `max` at EL2 that `vmlab-v8.5-el2` leaves out,
/// with the reason (card Z4 of phase asahi). The probe
/// `tests/qemu-max-el2-sysregs.txt` was taken at EL2 with E2H and TGE.
const EL2_LEFT_OUT: &[(&str, &str)] = &[
    ("SCTLR2_EL2", "Armv8.9 SCTLR2, after v8.5"),
    ("SCTLR2_EL12", "Armv8.9 SCTLR2, after v8.5"),
    ("HCRX_EL2", "Armv8.7 HCRX, after v8.5"),
    ("TCR2_EL2", "Armv8.9 TCR2, after v8.5"),
    ("TCR2_EL12", "Armv8.9 TCR2, after v8.5"),
    ("HFGRTR_EL2", "Armv8.6 fine-grained traps, after v8.5"),
    ("HFGWTR_EL2", "Armv8.6 fine-grained traps, after v8.5"),
    ("HFGITR_EL2", "Armv8.6 fine-grained traps, after v8.5"),
    ("HDFGRTR_EL2", "Armv8.6 fine-grained traps, after v8.5"),
    ("HDFGWTR_EL2", "Armv8.6 fine-grained traps, after v8.5"),
    (
        "VNCR_EL2",
        "Armv8.4 nested virtualization, E9 at the earliest",
    ),
    ("GCSCR_EL2", "the guarded control stack, after v8.5"),
    ("GCSPR_EL2", "the guarded control stack, after v8.5"),
    ("GCSCR_EL12", "the guarded control stack, after v8.5"),
    ("GCSPR_EL12", "the guarded control stack, after v8.5"),
    ("MAIR2_EL2", "Armv8.9 permission indirection, after v8.5"),
    ("MAIR2_EL12", "Armv8.9 permission indirection, after v8.5"),
    ("PIRE0_EL2", "Armv8.9 permission indirection, after v8.5"),
    ("PIR_EL2", "Armv8.9 permission indirection, after v8.5"),
    ("PIRE0_EL12", "Armv8.9 permission indirection, after v8.5"),
    ("PIR_EL12", "Armv8.9 permission indirection, after v8.5"),
    ("S2PIR_EL2", "Armv8.9 permission indirection, after v8.5"),
    ("AMAIR2_EL2", "Armv8.9 permission indirection, after v8.5"),
    ("AMAIR2_EL12", "Armv8.9 permission indirection, after v8.5"),
    (
        "SCXTNUM_EL2",
        "Armv8.5 CSV2_2 context numbers, which the model does not name",
    ),
    (
        "SCXTNUM_EL12",
        "Armv8.5 CSV2_2 context numbers, which the model does not name",
    ),
    ("MECIDR_EL2", "Armv9.2 memory encryption contexts"),
    ("CNTPOFF_EL2", "Armv8.6 ECV, after v8.5"),
    (
        "VSESR_EL2",
        "the virtual SError of RAS, with the traps of E9",
    ),
    (
        "VDISR_EL2",
        "the virtual SError of RAS, with the traps of E9",
    ),
    (
        "RMR_EL2",
        "no warm reset by the guest: a reset is a request of the machine",
    ),
    ("DACR32_EL2", "no AArch32 at any level"),
    ("IFSR32_EL2", "no AArch32 at any level"),
    ("FPEXC32_EL2", "no AArch32 at any level"),
    ("DBGVCR32_EL2", "no AArch32 at any level"),
    ("SPSR_irq", "no AArch32 at any level"),
    ("SPSR_abt", "no AArch32 at any level"),
    ("SPSR_und", "no AArch32 at any level"),
    ("SPSR_fiq", "no AArch32 at any level"),
];

#[test]
fn at_el2_the_rows_of_el2_are_what_qemus_max_answers_outside_the_allow_list() {
    let probe = probe_of(include_str!("../../tests/qemu-max-el2-sysregs.txt"));
    let mut state = State::reset_at_el2(0, &V8_5_EL2);
    state.system.regs[reg::HCR_EL2] = HCR_E2H | HCR_TGE | HCR_RW;
    state.refresh();
    let mut found = BTreeSet::new();
    let mut checked = 0;
    // Every encoding with op0 2 or 3, but those where our CPU answers
    // otherwise at EL1 already (T5 of phase-aarch64-v8x, `Lead::excluded`).
    let excluded = crate::oracle::lead::Lead::Max.excluded();
    for encoding in 0x8000..=0xffffu16 {
        if excluded.contains_key(&encoding) {
            continue;
        }
        let theirs = probe.get(&encoding);
        // An access that runs or traps for FP; an `MRS` of the ID space that
        // IDS traps is no register on either side.
        let answers =
            |row: usize, write: bool| matches!(check(row, write, &state), Ok(()) | Err(Denied::Fp));
        let ours = find(encoding).filter(|row| answers(*row, false) || answers(*row, true));
        let has = |column: &String| column != "u" && !column.starts_with("t6");
        let qemu_has =
            theirs.is_some_and(|(_, columns)| has(&columns["el1r"]) || has(&columns["el1w"]));
        match (ours, qemu_has) {
            (Some(row), true) => {
                checked += 1;
                // A write changes no bit that QEMU does not keep.
                let (_, columns) = theirs.unwrap();
                if let Some(ones) = columns
                    .get("ones")
                    .and_then(|ones| u64::from_str_radix(ones, 16).ok())
                    && ROWS[row].kind == Kind::Stored
                    && ROWS[row].needs.contains(Extensions::EL2)
                {
                    let mask = ROWS[row].mask & !1;
                    assert_eq!(
                        mask & !ones,
                        0,
                        "{}: ours {mask:#x}, QEMU {ones:#x}",
                        ROWS[row].name
                    );
                }
            }
            (None, false) => {}
            (Some(row), false) => {
                found.insert(ROWS[row].name.to_string());
            }
            (None, true) => {
                found.insert(theirs.unwrap().0.clone());
            }
        }
    }
    let mut allowed: BTreeSet<String> = EL2_LEFT_OUT
        .iter()
        .map(|(name, _)| name.to_string())
        .collect();
    // Ours alone: no GICv3 on the leader's machine, and Linux's AIC driver
    // reads it on the M1 (E3 of phase asahi).
    allowed.insert("ICH_HCR_EL2".into());
    assert!(found.iter().all(|name| allowed.contains(name)), "{found:?}");
    assert_eq!(found, allowed);
    assert_eq!(checked, 166);
    // At EL1 and on a model without EL2 every one of them is undefined.
    let el1 = State::reset_as(0, &V8_5_EL2);
    let v85 = State::reset_as(0, &V8_5);
    for (at, row) in ROWS.iter().enumerate() {
        if row.needs.contains(Extensions::EL2) {
            assert_eq!(
                check(at, false, &el1),
                Err(Denied::Undefined),
                "{}",
                row.name
            );
            assert_eq!(
                check(at, false, &v85),
                Err(Denied::Undefined),
                "{}",
                row.name
            );
        }
    }
}
