//! What our CPU answers to the system register probe of a QEMU CPU
//! (`examples/a64_sysprobe.rs`, card C6, and card Y2 of phase-aarch64-v8x).
//!
//! A probe file says what QEMU answered to `MRS` and `MSR` of every
//! register encoding, at EL1 and at EL0, after its reset. `differences`
//! runs the same instructions on our interpreter as a CPU model and names
//! the encodings where the answers are not the same. The tests of
//! `sysreg.rs` hold that set equal to an allow-list, and the lockstep keeps
//! the encodings of the set out of the streams of a leader (T5).

use crate::exception::Cause;
use crate::exec::Cpu;
use crate::state::State;
use crate::sysreg::{self, CpuModel, Kind, ROWS, Rw, reg};
use std::collections::{BTreeMap, BTreeSet};
use vmlab_hv_tcg::{FlatMemory, Memory};

const BASE: u64 = 0x4000_0000;
const VECTORS: u64 = BASE + 0x800;

/// What one `MRS` or `MSR` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// It ran. X0 after it.
    Ran(u64),
    /// It took an exception with this syndrome.
    Fault(u64),
}

impl Answer {
    /// As the probe writes a read.
    pub fn read(self) -> String {
        match self {
            Self::Ran(value) => format!("{value:x}"),
            other => other.wrote(),
        }
    }

    /// As the probe writes a write.
    pub fn wrote(self) -> String {
        match self {
            Self::Ran(_) => "ok".into(),
            Self::Fault(0x0200_0000) => "u".into(),
            Self::Fault(esr) => format!("t{esr:x}"),
        }
    }
}

/// One CPU that runs single system instructions from a fixed start.
pub struct Bench {
    pub cpu: Cpu<FlatMemory>,
    start: State,
}

impl Bench {
    pub fn new(model: &'static CpuModel, el0: bool, fp: bool) -> Self {
        Self::with(model, &[], el0, fp)
    }

    /// As `new`, with the rows of `resets` put to these values after the
    /// reset: the values that a leader's machine gives (`lead.rs`).
    pub fn with(model: &'static CpuModel, resets: &[(&str, u64)], el0: bool, fp: bool) -> Self {
        let mut state = State::reset_as(BASE, model);
        for (name, value) in resets {
            state.system.regs[sysreg::index(name)] = *value;
        }
        state.system.regs[reg::VBAR_EL1] = VECTORS;
        if fp {
            state.enable_fp();
        }
        if el0 {
            assert!(state.set_cpsr(0x3c0));
        }
        let cpu = Cpu::new(FlatMemory::new(BASE, vec![0; 0x1000]), state.clone());
        Self { cpu, start: state }
    }

    /// Run `word` with `x` in X0, and go on from the state after it unless
    /// it took an exception.
    pub fn run(&mut self, word: u32, x: u64) -> Answer {
        self.cpu
            .memory
            .write(BASE, &word.to_le_bytes())
            .expect("the bench has its word in memory");
        self.cpu.state.set_pc(BASE);
        self.cpu.state.set_x(0, x);
        self.cpu.step().expect("a system instruction steps");
        match self.cpu.taken {
            None => Answer::Ran(self.cpu.state.x(0)),
            Some(taken) => {
                assert!(matches!(taken.cause, Cause::Exception(_)));
                let esr = self.cpu.state.system.regs[reg::ESR_EL1];
                // Back to the level of the bench, with what was written.
                let mut state = self.start.clone();
                state.system = self.cpu.state.system.clone();
                state.system.regs[reg::ESR_EL1] = self.start.system.regs[reg::ESR_EL1];
                state.system.regs[reg::ELR_EL1] = self.start.system.regs[reg::ELR_EL1];
                state.system.regs[reg::SPSR_EL1] = self.start.system.regs[reg::SPSR_EL1];
                state.slots = self.cpu.state.slots;
                state.refresh();
                self.cpu.state = state;
                Answer::Fault(esr)
            }
        }
    }

    pub fn fresh(&mut self) {
        self.cpu.state = self.start.clone();
    }

    pub fn mrs(&mut self, encoding: u16) -> Answer {
        self.run(0xd520_0000 | u32::from(encoding) << 5, 0)
    }

    pub fn msr(&mut self, encoding: u16, value: u64) -> Answer {
        self.run(0xd500_0000 | u32::from(encoding) << 5, value)
    }

    pub fn named(&mut self, name: &str) -> Answer {
        self.mrs(ROWS[sysreg::index(name)].encoding)
    }

    pub fn set(&mut self, name: &str, value: u64) -> Answer {
        self.msr(ROWS[sysreg::index(name)].encoding, value)
    }
}

/// The lines of a probe file by encoding: the name and the columns by name.
pub type Probe = BTreeMap<u16, (String, BTreeMap<String, String>)>;

/// Read a probe file.
pub fn parse(text: &str) -> Probe {
    let mut lines = BTreeMap::new();
    for line in text.lines().filter(|line| {
        !line.starts_with('#') && !line.starts_with("pstate") && !line.starts_with("ccsidr")
    }) {
        let mut parts = line.split_whitespace();
        let (Some(encoding), Some(name)) = (parts.next(), parts.next()) else {
            continue;
        };
        let Ok(encoding) = u16::from_str_radix(encoding, 16) else {
            continue;
        };
        let name = name.split('/').next().unwrap_or(name).to_string();
        let columns = parts
            .filter_map(|part| part.split_once('='))
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect();
        lines.insert(encoding, (name, columns));
    }
    lines
}

/// The bits of a register that a comparison under the mask of the model
/// looks at (T4 of phase-aarch64-v8x): the bits that a write changes in a
/// stored row, the FP control bits of the model in FPCR, and every bit of
/// any other register. `None`: the register is compared whole.
pub fn model_mask(row: usize) -> Option<u64> {
    let info = &ROWS[row];
    match info.kind {
        Kind::Stored
            if (info.el1 == Rw::Rw || info.el2 == Rw::Rw)
                && info.mask != 0
                && info.mask != u64::MAX =>
        {
            Some(info.mask)
        }
        Kind::Special(sysreg::Special::Fpcr) => Some(sysreg::FPCR_MASK),
        _ => None,
    }
}

/// The answer as a number, where it is one.
fn number(text: &str) -> Option<u64> {
    u64::from_str_radix(text, 16).ok()
}

/// Whether `ours` is `theirs` under `mask`, where both are values.
fn same_under(ours: &str, theirs: &str, mask: Option<u64>) -> bool {
    match (mask, number(ours), number(theirs)) {
        (Some(mask), Some(ours), Some(theirs)) => ours & mask == theirs & mask,
        _ => ours == theirs,
    }
}

/// The encodings where our CPU as `model`, with the rows of `resets` put
/// to their values, answers something else than the probe says. A value
/// of a register in a row for which `mask` gives a mask is compared under
/// that mask (T4). The names are those of the probe, or of
/// `sysreg::name` for an encoding that the probe does not list.
pub fn differences(
    model: &'static CpuModel,
    resets: &[(&str, u64)],
    probe: &Probe,
    mask: &dyn Fn(usize) -> Option<u64>,
) -> BTreeMap<u16, String> {
    let mut el1 = Bench::with(model, resets, false, false);
    let mut el0 = Bench::with(model, resets, true, false);
    let mut fp = Bench::with(model, resets, false, true);
    let mut found = BTreeMap::new();
    for encoding in 0x8000..=0xffffu16 {
        let mask = sysreg::find(encoding).and_then(mask);
        let mut ours = BTreeMap::new();
        for (bench, read, wrote) in [(&mut el1, "el1r", "el1w"), (&mut el0, "el0r", "el0w")] {
            bench.fresh();
            let value = bench.mrs(encoding);
            let back = match value {
                Answer::Ran(value) => value,
                Answer::Fault(_) => 0,
            };
            ours.insert(read, value.read());
            ours.insert(wrote, bench.msr(encoding, back).wrote());
        }
        fp.fresh();
        let value = fp.mrs(encoding);
        let back = match value {
            Answer::Ran(value) => value,
            Answer::Fault(_) => 0,
        };
        let with_fp = (value.read(), fp.msr(encoding, back).wrote());
        let all_undefined = ours.values().all(|column| column == "u") && with_fp.0 == "u";
        let Some((name, theirs)) = probe.get(&encoding) else {
            if !all_undefined {
                found.insert(encoding, sysreg::name(encoding));
            }
            continue;
        };
        let mut same = true;
        for (key, value) in &ours {
            let Some(expected) = theirs.get(*key) else {
                same = false;
                continue;
            };
            // A counter, and a register that the probe itself had set.
            let any = (expected == "time" || expected == "probe") && value.len() < 17;
            same &= any
                || same_under(value, expected, mask)
                || (value != "u" && value != "ok" && expected == "probe");
        }
        // With FP enabled, where the file gives it.
        let expected_fp = theirs.get("fp").or(theirs.get("el1r"));
        let expected_fpw = theirs.get("fpw").or(theirs.get("el1w"));
        if let Some(expected_fp) = expected_fp
            && expected_fp != "time"
            && expected_fp != "probe"
        {
            same &= same_under(&with_fp.0, expected_fp, mask);
        }
        same &= expected_fpw.is_some_and(|expected| *expected == with_fp.1);
        // What a write of all ones and of zero leaves, where the probe
        // tried: all ones, but never SCTLR_EL1.M.
        if let (Some(ones), Some(zeros)) = (theirs.get("ones"), theirs.get("zeros")) {
            fp.fresh();
            let pattern = if encoding == 0xc080 { !1 } else { u64::MAX };
            fp.msr(encoding, pattern);
            same &= same_under(&fp.mrs(encoding).read(), ones, mask);
            fp.msr(encoding, 0);
            same &= same_under(&fp.mrs(encoding).read(), zeros, mask);
        }
        if !same {
            found.insert(encoding, name.clone());
        }
    }
    found
}

/// The probe file and the names of the encodings of `differences`, as a
/// set of names, for the tests that compare it with an allow-list.
pub fn difference_names(
    model: &'static CpuModel,
    resets: &[(&str, u64)],
    probe: &Probe,
    mask: &dyn Fn(usize) -> Option<u64>,
) -> BTreeSet<String> {
    differences(model, resets, probe, mask)
        .into_values()
        .collect()
}
