//! The CSR table of card C4 (DESIGN.md, "CSRs the templates touch"): a row
//! for each of the 104 CSRs that the three boots of M2 access, or none
//! where the CSR is a probe that traps on the hart of `rv64-3b.json`, and
//! the answers of the Sail C model for every CSR number: the probes of
//! `oracle/csrs.txt`, which `just tcg-rv64-csr-probe` made against the
//! model, replayed on this core. A read probe reads all 4096 numbers in M,
//! S and U with the counters enabled and not; a write probe writes every
//! row with four patterns, reads it back and restores it, in each mode.
use vmlab_hv_tcg_rv64::csr;
use vmlab_hv_tcg_rv64::oracle::corpus::{parse_probes, replay_probe};
use vmlab_hv_tcg_rv64::oracle::privileged::PROBES;

/// The 104 numbers of the measured list, with whether the hart has the
/// CSR. `false`: the boot only probes it, and the model traps.
const MEASURED: &[(u16, &str, bool)] = &[
    (0x001, "fflags", true),
    (0x002, "frm", true),
    (0x003, "fcsr", true),
    (0x100, "sstatus", true),
    (0x104, "sie", true),
    (0x105, "stvec", true),
    (0x106, "scounteren", true),
    (0x140, "sscratch", true),
    (0x141, "sepc", true),
    (0x142, "scause", true),
    (0x143, "stval", true),
    (0x144, "sip", true),
    (0x180, "satp", true),
    (0x10c, "sstateen0", false),
    (0x14d, "stimecmp", false),
    (0xda0, "scountovf", false),
    (0x300, "mstatus", true),
    (0x301, "misa", true),
    (0x302, "medeleg", true),
    (0x303, "mideleg", true),
    (0x304, "mie", true),
    (0x305, "mtvec", true),
    (0x306, "mcounteren", true),
    (0x30a, "menvcfg", true),
    (0x320, "mcountinhibit", true),
    (0x340, "mscratch", true),
    (0x341, "mepc", true),
    (0x342, "mcause", true),
    (0x343, "mtval", true),
    (0x344, "mip", true),
    (0xf11, "mvendorid", true),
    (0xf12, "marchid", true),
    (0xf13, "mimpid", true),
    (0xf14, "mhartid", true),
    (0x30c, "mstateen0", false),
    (0x321, "mcyclecfg", false),
    (0x7a0, "tselect", false),
    (0xfb0, "mtopi", false),
    (0x3a0, "pmpcfg0", true),
    (0x3c0, "pmpaddr16", false),
    (0xc00, "cycle", true),
    (0xc01, "time", true),
    (0xc02, "instret", true),
];

#[test]
fn each_of_the_104_measured_csrs_has_its_row_or_none() {
    let mut all: Vec<(u16, String, bool)> = MEASURED
        .iter()
        .map(|(n, name, present)| (*n, name.to_string(), *present))
        .collect();
    for i in 0..16u16 {
        all.push((0x3b0 + i, format!("pmpaddr{i}"), true));
    }
    for i in 3..19u16 {
        all.push((0x320 + i, format!("mhpmevent{i}"), true));
    }
    for i in 3..32u16 {
        all.push((0xb00 + i, format!("mhpmcounter{i}"), true));
    }
    assert_eq!(all.len(), 104);
    for (number, name, present) in &all {
        match csr::name(*number) {
            Some(row) => {
                assert!(present, "{name} ({number:#x}) has a row: {row}");
                assert_eq!(&row, name, "{number:#x}");
            }
            None => assert!(!present, "{name} ({number:#x}) has no row"),
        }
    }
}

#[test]
fn every_csr_number_answers_as_the_sail_model_does() {
    let text = include_str!("../oracle/csrs.txt");
    let cases = parse_probes(text).expect("parse oracle/csrs.txt");
    assert_eq!(cases.len(), PROBES.len(), "a case for each probe");
    let mut failures = Vec::new();
    for case in &cases {
        if let Err(error) = replay_probe(case) {
            failures.push(error);
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
