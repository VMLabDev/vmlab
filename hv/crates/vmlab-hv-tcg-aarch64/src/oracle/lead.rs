//! The leaders of the instruction lockstep (T1 to T5 of
//! `hv/docs/plans/phase-aarch64-v8x/DESIGN.md`).
//!
//! The lockstep of phase 3d had one leader, QEMU's `cortex-a53`. Card Y2
//! adds two. `neoverse-n1` leads the sets that it has (T1) and runs our
//! core as `QEMU_NEOVERSE_N1`, its ID values row by row. QEMU's `max`
//! without SVE, SME and pointer authentication leads the rest (T2) and runs
//! our core as the model `vmlab-v8.5` itself. Both are later CPUs than the
//! model at its first state, so the lockstep against them compares the
//! system state under the mask of the model (T4), and the streams put a
//! value into a register only inside that mask. Against `max` a word that
//! we decode to Undefined and the leader runs is no difference when the
//! pinned LLVM tables give it to a feature outside the model (T3). The
//! registers where the model and the leader answer otherwise (`excluded`)
//! stay out of the streams, each with its reason (T5).
//!
//! QEMU is a black box here: what this module knows of a leader comes from
//! its probe file (`tests/qemu-*-sysregs.txt`) and its ID registers.

use super::probe::{self, Probe};
use super::translate::{self, Profile};
use crate::generated::decode::{FEATURE_NAMES, Features, decode_for};
use crate::state::State;
use crate::sysreg::{self, CpuModel, Extensions, Kind, ROWS, Rw, System};
use std::collections::BTreeMap;
use std::sync::OnceLock;

/// A CPU of QEMU that leads the lockstep.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lead {
    /// The leader of phase 3d.
    #[default]
    CortexA53,
    /// T1: the sets that `neoverse-n1` has (M2d).
    NeoverseN1,
    /// T2: `-cpu max,sve=off,sme=off,pauth=off` (M2b, M2c).
    Max,
    /// `max` with pointer authentication by QARMA5 (`pauth-qarma5=on`,
    /// M2c), our core as `vmlab-v8.5-pauth` (card Y13).
    MaxPauth,
    /// The same QEMU CPU as `Max`, which has BTI and cannot turn it off
    /// (M2b), with our core as `vmlab-v8.5-bti` (N16, card Y14).
    MaxBti,
}

/// The bits of PSTATE that an Armv8.0 CPU with EL0 and EL1 in AArch64 has:
/// N, Z, C and V, IL, D, A, I and F, the level and the stack pointer.
pub const PSTATE_V8_0: u32 = 0xf010_03cf;

/// The bits of a register that the model gives a meaning, where QEMU's
/// `cortex-a53` stores more of a write than that, so that the row mask of
/// our table (which is QEMU's) is wider than the model. From the layout of
/// the registers in Armv8.0, which is general knowledge of the
/// architecture. SCTLR_EL1: M, A, C, SA, SA0, CP15BEN, ITD, SED, UMA, I,
/// DZE, UCT, nTWI, nTWE, WXN, E0E, EE and UCI, without the bits that v8.0
/// calls RES1 and a later version gives a meaning (EOS, TSCXT, EIS, SPAN,
/// nTLSMD, LSMAOE), which keep the value of our reset. SPSR_EL1: N, Z, C
/// and V, SS, IL, D, A, I and F and M[4:0].
const MEANING: [(&str, u64); 2] = [("SCTLR_EL1", 0x070d_d3bf), ("SPSR_EL1", 0xf030_03df)];

/// The bits that the system features of a model (card Y6) add to the
/// meaning of a register (`MEANING`), and to PSTATE: SPAN, nAA and EnRCTX
/// in SCTLR_EL1, PAN and UAO in PSTATE and SPSR_EL1.
fn meaning_of(model: &CpuModel, name: &str) -> u64 {
    let has = |extension| model.extensions.contains(extension);
    let bit = |extension, bit: u32| if has(extension) { 1u64 << bit } else { 0 };
    match name {
        "SCTLR_EL1" => {
            // EnIA, EnIB, EnDA and EnDB on a model with pointer
            // authentication (card Y13).
            let pac = if model.pac.is_some() {
                1 << 31 | 1 << 30 | 1 << 27 | 1 << 13
            } else {
                0
            };
            pac | bit(Extensions::PAN, 23)
                | bit(Extensions::LSE2, 6)
                | bit(Extensions::SPECRES, 10)
                | bit(Extensions::BTI, 35)
                | bit(Extensions::BTI, 36)
        }
        "SPSR_EL1" | "PSTATE" => {
            bit(Extensions::PAN, 22)
                | bit(Extensions::UAO, 23)
                | bit(Extensions::BTI, 10)
                | bit(Extensions::BTI, 11)
        }
        _ => 0,
    }
}

/// The rows of our table that a leader's machine gives another value than
/// ours, which is no part of the CPU model: the frequency of the generic
/// timer of QEMU's `max` is 1 GHz.
const MAX_RESETS: [(&str, u64); 1] = [("CNTFRQ_EL0", 1_000_000_000)];

/// The reasons of T5, by which `why` names an encoding of `excluded`.
pub const WHY_LEFT_OUT: &str = "a register that the model leaves out by decision (the PMU, 3d:V5)";
pub const WHY_LATER: &str = "a register that the leader has and the model does not";
pub const WHY_ID: &str = "an identification value: the leader is another CPU than the model";

impl Lead {
    pub const ALL: [Self; 5] = [
        Self::CortexA53,
        Self::NeoverseN1,
        Self::Max,
        Self::MaxPauth,
        Self::MaxBti,
    ];

    /// QEMU's `max` leads: as `vmlab-v8.5`, as `vmlab-v8.5-pauth` with
    /// pointer authentication, or as `vmlab-v8.5-bti`. The rules of T2 to
    /// T5 that name that leader.
    pub fn is_max(self) -> bool {
        matches!(self, Self::Max | Self::MaxPauth | Self::MaxBti)
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|lead| lead.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::CortexA53 => "cortex-a53",
            Self::NeoverseN1 => "neoverse-n1",
            Self::Max => "max",
            Self::MaxPauth => "max-pauth",
            Self::MaxBti => "max-bti",
        }
    }

    /// QEMU's `-cpu`. `None`: `cortex-a53`, the default of the leader.
    pub fn cpu(self) -> Option<&'static str> {
        match self {
            Self::CortexA53 => None,
            Self::NeoverseN1 => Some("neoverse-n1"),
            Self::Max | Self::MaxBti => Some("max,sve=off,sme=off,pauth=off"),
            Self::MaxPauth => Some("max,sve=off,sme=off,pauth-qarma5=on"),
        }
    }

    /// The CPU that our side runs as.
    pub fn model(self) -> &'static CpuModel {
        match self {
            Self::CortexA53 => &sysreg::QEMU_CORTEX_A53,
            Self::NeoverseN1 => &sysreg::QEMU_NEOVERSE_N1,
            Self::Max => &sysreg::V8_5,
            Self::MaxPauth => &sysreg::V8_5_PAUTH,
            Self::MaxBti => &sysreg::V8_5_BTI,
        }
    }

    /// The rows that our side starts with the leader's value, beyond the
    /// model (`MAX_RESETS`).
    pub fn resets(self) -> &'static [(&'static str, u64)] {
        match self {
            Self::Max | Self::MaxPauth | Self::MaxBti => &MAX_RESETS,
            _ => &[],
        }
    }

    /// The probe file of the leader.
    pub fn probe_text(self) -> &'static str {
        match self {
            Self::CortexA53 => include_str!("../../tests/qemu-cortex-a53-sysregs.txt"),
            Self::NeoverseN1 => include_str!("../../tests/qemu-neoverse-n1-sysregs.txt"),
            Self::Max | Self::MaxBti => include_str!("../../tests/qemu-max-sysregs.txt"),
            Self::MaxPauth => include_str!("../../tests/qemu-max-pauth-sysregs.txt"),
        }
    }

    pub fn probe(self) -> &'static Probe {
        static PROBES: [OnceLock<Probe>; 5] = [const { OnceLock::new() }; 5];
        PROBES[self as usize].get_or_init(|| probe::parse(self.probe_text()))
    }

    /// The system state is compared under the mask of the model, and the
    /// streams write inside it (T4). The leader of phase 3d is the CPU of
    /// the model, so not for it.
    pub fn masked(self) -> bool {
        self != Self::CortexA53
    }

    /// The bits of PSTATE and of SPSR_EL1 that are compared: those of
    /// Armv8.0, and DIT and SSBS where the model has them (card Y3).
    pub fn pstate_mask(self) -> u32 {
        if self.masked() {
            PSTATE_V8_0 | (self.later_pstate() | meaning_of(self.model(), "PSTATE")) as u32
        } else {
            u32::MAX
        }
    }

    /// The bits of PSTATE after Armv8.0 that the model has, in the layout
    /// of an SPSR: DIT (bit 24) and SSBS (bit 12).
    fn later_pstate(self) -> u64 {
        let system = System::reset(self.model());
        u64::from(sysreg::DIT.holds(&system)) << 24 | u64::from(sysreg::SSBS.holds(&system)) << 12
    }

    /// The bits of the register in row `row` that the model has, and the
    /// value of the others in our reset (T4). `None`: every bit, or a
    /// leader without the mask.
    pub fn write_mask(self, row: usize) -> Option<(u64, u64)> {
        if !self.masked() {
            return None;
        }
        // A register of EL2 with E2H set has the layout of its EL1 twin
        // (card Z4 of phase asahi).
        let name = match ROWS[row].name {
            "SCTLR_EL2" => "SCTLR_EL1",
            "SPSR_EL2" => "SPSR_EL1",
            name => name,
        };
        let mut mask =
            probe::model_mask(row).or_else(|| (name == "SPSR_EL1").then_some(u64::MAX))?;
        // E2H reads as one on our side (E1 of phase asahi), and the leader
        // has it clear until the image sets it.
        if ROWS[row].name == "HCR_EL2" {
            mask &= !sysreg::HCR_E2H;
        }
        if let Some((_, meaning)) = MEANING.iter().find(|(named, _)| *named == name) {
            // The bits of a later version that the model has (card Y3):
            // DIT and SSBS in SPSR_EL1, DSSBS in SCTLR_EL1; and those of
            // its system features (card Y6, `meaning_of`).
            let later = match name {
                "SPSR_EL1" => self.later_pstate(),
                _ if self.later_pstate() & 1 << 12 != 0 => sysreg::sctlr::DSSBS,
                _ => 0,
            };
            mask &= meaning | later | meaning_of(self.model(), name);
        }
        let fixed = match ROWS[row].kind {
            Kind::Stored => System::reset(self.model()).regs[row] & !mask,
            _ => 0,
        };
        Some((mask, fixed))
    }

    /// The mask under which a compared register is compared (T4).
    pub fn compare_mask(self, row: Option<usize>) -> u64 {
        row.and_then(|row| self.write_mask(row))
            .map_or(u64::MAX, |(mask, _)| mask)
    }

    /// The encodings where our CPU as `model` with `resets` answers to `MRS`
    /// and `MSR` otherwise than the probe of the leader says, under the
    /// mask of the model: T5. Empty for the leader of phase 3d, whose
    /// differences are `sysreg::QEMU_DIFFERENCES` and `system::agreed`.
    pub fn excluded(self) -> &'static BTreeMap<u16, String> {
        static EXCLUDED: [OnceLock<BTreeMap<u16, String>>; 5] = [const { OnceLock::new() }; 5];
        EXCLUDED[self as usize].get_or_init(|| {
            if self.masked() {
                probe::differences(self.model(), self.resets(), self.probe(), &|row| {
                    self.write_mask(row).map(|(mask, _)| mask)
                })
            } else {
                BTreeMap::new()
            }
        })
    }

    /// Why an encoding of `excluded` answers otherwise. `None`: no reason
    /// is known, which the tests refuse.
    pub fn why(self, encoding: u16) -> Option<&'static str> {
        let row = sysreg::find(encoding);
        let id_space = encoding & 0xff80 == 0xc000;
        let ours_absent = match row {
            None => true,
            Some(row) => matches!(ROWS[row].kind, Kind::Absent(_)),
        };
        let theirs = self.probe().contains_key(&encoding);
        match row {
            Some(row) if matches!(ROWS[row].kind, Kind::Absent(_)) => Some(WHY_LEFT_OUT),
            _ if id_space => Some(WHY_ID),
            Some(row) if ROWS[row].el1 == Rw::Ro || ROWS[row].name == sysreg::ID_RESERVED => {
                Some(WHY_ID)
            }
            _ if ours_absent && theirs => Some(WHY_LATER),
            _ => None,
        }
    }

    /// Whether a stream of system instructions can name the encoding: both
    /// sides answer the same.
    pub fn agreed(self, encoding: u16) -> bool {
        match self {
            Self::CortexA53 => super::system::agreed(encoding),
            _ => !self.excluded().contains_key(&encoding),
        }
    }

    /// T3: our side took the Undefined Instruction exception at `word` and
    /// the leader ran it. The name of the record and its features when the
    /// pinned LLVM tables give the word to a feature outside the model.
    /// Against `neoverse-n1` only a record of a set of the decoder that the
    /// model does not have yet counts (it lands card by card), and against
    /// `cortex-a53` nothing.
    pub fn outside(self, word: u32) -> Option<String> {
        if self == Self::CortexA53 {
            return None;
        }
        let features = self.model().features;
        if decode_for(word, features).is_some() {
            return None;
        }
        if let Some(decoded) = decode_for(word, Features::ALL) {
            let info = decoded.record.info();
            if !features.contains(info.features) {
                return Some(format!(
                    "{} ({})",
                    decoded.record.name(),
                    feature_names(Features(info.features.0 & !features.0))
                ));
            }
        }
        if !self.is_max() {
            return None;
        }
        outside_records()
            .iter()
            .find(|(mask, value, _)| word & mask == *value)
            .map(|(_, _, text)| (*text).to_string())
    }

    /// The record of `tests/outside.txt` that `word` is, against `max`
    /// only: a word of a feature outside the model that the leader has,
    /// also where our decoder gives the word to a less specific record (a
    /// `WFIT` is an `MSR` of no register to it). An executed encoding of
    /// such a record is no part of the executed phase (T3, card Y9).
    pub fn listed_outside(self, word: u32) -> Option<&'static str> {
        if !self.is_max() {
            return None;
        }
        outside_records()
            .iter()
            .find(|(mask, value, _)| word & mask == *value)
            .map(|(_, _, text)| *text)
    }

    /// Whether the instruction takes the round out of what the lockstep
    /// follows against this leader, beyond `system::unfollowed`. `x`: X0
    /// to X30 before it. The text says why.
    pub fn unfollowed(self, encoding: u32, x: &[u64; 31], state: &State) -> Option<&'static str> {
        // QEMU's `max` has AArch32 at EL1, and the model has no AArch32.
        let spsr = if state.context.el == 2 {
            sysreg::reg::SPSR_EL2
        } else {
            sysreg::reg::SPSR_EL1
        };
        if self.is_max()
            && (encoding == super::asm::ERET || encoding & !(1 << 10) == 0xd69f_0bff)
            && state.context.el != 0
            && state.system.regs[spsr] & 0x10 != 0
        {
            return Some("a return to AArch32, which max has at EL1 and the model does not");
        }
        // Against `max` with pointer authentication and the MMU off: a
        // branch, a return or an exception return that authenticates to an
        // address above the 40 bits of the model, where `max` with its 52
        // bits takes an external abort (card Y13).
        if self == Self::MaxPauth
            && state.sctlr() & 1 == 0
            && let Some(target) = authenticated_target(encoding, x, state)
            && target >> 40 != 0
        {
            return Some("a branch above the physical addresses of the model, with the MMU off");
        }
        // Against `max` with pointer authentication: a load that
        // authenticates outside the RAM of the image (from 0x4200_0000 to
        // the end of the 64 MiB of a round), where the leader has other
        // memory, or the device tree that QEMU writes at a reset (card Y13).
        if self == Self::MaxPauth
            && let Some(address) = authenticated_load(encoding, x, state)
            && !(0x4200_0000..0x4400_0000 - 8).contains(&address)
        {
            return Some("a load of pointer authentication outside the image");
        }
        // Against `max` with pointer authentication: a size of a half
        // outside 16 to 39, which the code field of `max` takes as FEAT_TTST
        // (up to 48) and FEAT_LVA (down to 12) have it, and the model does
        // not (card Y13).
        if self == Self::MaxPauth
            && encoding & 0xffe0_0000 == 0xd500_0000
            && state.context.el != 0
            && sysreg::find((encoding >> 5) as u16).is_some_and(|row| {
                ROWS[sysreg::redirect_at(row, state.context.el)].name == "TCR_EL1"
            })
        {
            let value = match encoding & 31 {
                31 => 0,
                rt => x[rt as usize],
            };
            let sizes = [value & 63, value >> 16 & 63];
            if sizes.iter().any(|size| !(16..=39).contains(size)) {
                return Some("a size of a half that max takes with FEAT_TTST or FEAT_LVA (Y13)");
            }
            // MTX0 and MTX1 (the bits 60 and 61) take the bits 59 to 56 out
            // of the code field on `max`, which has FEAT_MTE4.
            if value & (3 << 60) != 0 {
                return Some("MTX0 or MTX1, which take a tag out of the code field on max (Y13)");
            }
        }
        // `MSR <register>, Xt` at EL1 with a bit outside the mask of the
        // model that is not the bit of our reset. The stream puts the mask
        // in front of each write (T4), but a branch can land on the `MSR`
        // itself. SPSR_EL1 is left alone: the vector table writes back what
        // an exception saved, and the bits that a later leader adds there
        // are compared under the mask.
        if self.masked() && encoding & 0xffe0_0000 == 0xd500_0000 && state.context.el != 0 {
            let value = match encoding & 31 {
                31 => 0,
                rt => x[rt as usize],
            };
            if let Some(row) = sysreg::find((encoding >> 5) as u16)
                && let row = sysreg::redirect_at(row, state.context.el)
                && ROWS[row].name != "SPSR_EL1"
                && ROWS[row].name != "SPSR_EL2"
                && let Some((mask, fixed)) = self.write_mask(row)
                && value & !mask != fixed
            {
                return Some("a write of a bit that the model does not have (T4)");
            }
        }
        None
    }

    /// The walks of the group `mmu` against this leader: what the CPU that
    /// our side runs as and the leader both have, and no bit that a later
    /// extension gives a meaning where the leader is a later CPU.
    pub fn profile(self) -> Profile {
        match self {
            Self::CortexA53 => translate::CORTEX_A53,
            // `QEMU_NEOVERSE_N1` has the ID values of the leader: the 4K,
            // 16K and 64K granules and 48 bits. The group runs the three at
            // 40 bits, as against `cortex-a53`; card Y7 added 16K.
            Self::NeoverseN1 => Profile {
                granules: &[12, 14, 16],
                pa_bits: 40,
                strict: true,
                extensions: sysreg::NEOVERSE_N1_EXTENSIONS,
            },
            // `vmlab-v8.5`: the 4K and the 16K granule (card Y7), and 40
            // bits, with its system features (card Y6).
            Self::Max | Self::MaxPauth => Profile {
                granules: &[12, 14],
                pa_bits: 40,
                strict: true,
                extensions: sysreg::V8_5_EXTENSIONS,
            },
            // The same with BTI (card Y14): guarded pages, landing pads
            // in the `RET` page and every kind of indirect branch.
            Self::MaxBti => Profile {
                granules: &[12, 14],
                pa_bits: 40,
                strict: true,
                extensions: sysreg::V8_5_BTI.extensions,
            },
        }
    }
}

/// Where a branch, a return or an exception return of pointer
/// authentication goes from `state` with X0 to X30 `x`, where the check
/// passes. `None`: another instruction, or a check that fails.
fn authenticated_target(encoding: u32, x: &[u64; 31], state: &State) -> Option<u64> {
    use crate::generated::decode::FormatClass;
    use crate::helpers::pauth::{self, Key, Operation};
    let decoded = decode_for(encoding, state.system.model.features)?;
    let format = decoded.record.info().format;
    let reg = |n: u32| match n {
        31 => state.sp(),
        n => x[n as usize],
    };
    let key = if encoding & (1 << 10) != 0 {
        Key::Ib
    } else {
        Key::Ia
    };
    let (pointer, modifier) = match format {
        FormatClass::AuthBranchTwoOperands => (
            x.get((encoding >> 5 & 31) as usize).copied()?,
            reg(encoding & 31),
        ),
        FormatClass::AuthOneOperand => (x.get((encoding >> 5 & 31) as usize).copied()?, 0),
        FormatClass::AuthReturn if encoding & 0xffff_fbff == 0xd65f_0bff => (x[30], state.sp()),
        FormatClass::AuthReturn => (
            state.system.regs[crate::exception::elr_row(state)],
            state.sp(),
        ),
        _ => return None,
    };
    let (target, checked) = pauth::run(state, Operation::Combined, key, pointer, modifier);
    checked.then(|| state.untagged(target))
}

/// The address of `LDRAA` or `LDRAB` from `state` with X0 to X30 `x`,
/// where the check passes.
fn authenticated_load(encoding: u32, x: &[u64; 31], state: &State) -> Option<u64> {
    use crate::generated::decode::FormatClass;
    use crate::helpers::pauth::{self, Key, Operation};
    let decoded = decode_for(encoding, state.system.model.features)?;
    if decoded.record.info().format != FormatClass::BaseAuthLoad {
        return None;
    }
    let base = match encoding >> 5 & 31 {
        31 => state.sp(),
        n => x[n as usize],
    };
    let key = if encoding & (1 << 23) != 0 {
        Key::Db
    } else {
        Key::Da
    };
    let (pointer, checked) = pauth::run(state, Operation::Combined, key, base, 0);
    let offset = ((encoding >> 22 & 1) << 9 | (encoding >> 12 & 0x1ff)) as u64;
    let offset = ((offset << 54) as i64 >> 54) * 8;
    checked.then(|| pointer.wrapping_add(offset as u64))
}

/// The LLVM names of the features of a set of bits.
fn feature_names(features: Features) -> String {
    FEATURE_NAMES
        .iter()
        .enumerate()
        .filter(|(bit, _)| features.0 & (1 << bit) != 0)
        .map(|(_, name)| *name)
        .collect::<Vec<_>>()
        .join(",")
}

/// The records of `tests/outside.txt`: the mask and the value of their
/// fixed bits, and the record with its features.
fn outside_records() -> &'static [(u32, u32, &'static str)] {
    static RECORDS: OnceLock<Vec<(u32, u32, &'static str)>> = OnceLock::new();
    RECORDS.get_or_init(|| {
        include_str!("../../tests/outside.txt")
            .lines()
            .filter(|line| !line.starts_with('#') && !line.is_empty())
            .filter_map(|line| {
                let (mask, rest) = line.split_once(' ')?;
                let (value, text) = rest.split_once(' ')?;
                Some((
                    u32::from_str_radix(mask, 16).ok()?,
                    u32::from_str_radix(value, 16).ok()?,
                    text,
                ))
            })
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_leader_has_its_cpu_and_its_model() {
        for lead in Lead::ALL {
            assert_eq!(Lead::named(lead.name()), Some(lead));
            assert!(lead.probe().len() > 150, "{}", lead.name());
            assert!(lead.model().features.contains(Features::SET_3D));
        }
        // The sets that each leader leads (T1, T2): card Y3 gave
        // `neoverse-n1` LOR and LRCPC, card Y4 LSE, card Y8 half precision,
        // RDM and DotProd, and `max` all of the sets of the three cards.
        assert_eq!(Lead::CortexA53.model().features, Features::SET_3D);
        assert_eq!(
            Lead::NeoverseN1.model().features,
            Features(
                Features::SET_3D.0
                    | Features::SET_LOR.0
                    | Features::SET_RCPC.0
                    | Features::SET_LSE.0
                    | sysreg::Y8_SETS_NEOVERSE_N1.0
            )
        );
        assert!(Lead::Max.model().features.contains(Features::SET_LSE));
        assert!(Lead::Max.model().features.contains(Features::SET_SB));
        assert!(Lead::Max.model().features.contains(sysreg::Y8_SETS));
        assert_eq!(Lead::named("cortex-a72"), None);
        assert_eq!(Lead::Max.model().name, "vmlab-v8.5");
    }

    #[test]
    fn the_cpu_of_neoverse_n1_is_the_3d_cpu_with_the_values_of_its_probe() {
        let probe = Lead::NeoverseN1.probe();
        for (name, value) in sysreg::QEMU_NEOVERSE_N1.resets {
            let row = &ROWS[sysreg::index(name)];
            assert_ne!(row.reset, *value, "{name}");
            assert_eq!(
                probe[&row.encoding].1["el1r"],
                format!("{value:x}"),
                "{name}"
            );
        }
        // R1: LSE, RDM, DotProd and FP16 in the ID registers of the leader.
        let isar0 = 0x1000_1021_1120u64;
        assert_eq!(
            ((isar0 >> 20) & 15, (isar0 >> 28) & 15, (isar0 >> 44) & 15),
            (2, 1, 1)
        );
        let pfr0 = 0x1100_0000_1011_0012u64;
        assert_eq!(((pfr0 >> 16) & 15, (pfr0 >> 20) & 15), (1, 1));
        assert_eq!(probe[&0xc030].1["el1r"], format!("{isar0:x}"));
        assert_eq!(probe[&0xc020].1["el1r"], format!("{pfr0:x}"));
        assert_eq!(sysreg::model_named("vmlab-v8.5"), Some(&sysreg::V8_5));
        assert_eq!(sysreg::model_named("vmlab-v8.0"), Some(&sysreg::V8_0));
        assert_eq!(sysreg::model_named("qemu-neoverse-n1"), None);
    }

    #[test]
    fn the_mask_of_t4_comes_from_the_rows_of_the_model() {
        let row = |name: &str| sysreg::index(name);
        assert_eq!(Lead::CortexA53.write_mask(row("SCTLR_EL1")), None);
        // The Armv8.0 fields; both models have SSBS (card Y3): DSSBS in
        // SCTLR_EL1, SSBS in SPSR_EL1, and only `vmlab-v8.5` has DIT; and
        // the bits of the system features of the model (card Y6): SPAN for
        // both, nAA and EnRCTX for `vmlab-v8.5`, PAN and UAO in SPSR_EL1 and
        // PSTATE.
        for (lead, sctlr, spsr) in [
            (Lead::NeoverseN1, 0x078d_d3bf, 0xf0f0_13df),
            (Lead::Max, 0x078d_d7ff, 0xf1f0_13df),
            // EnIA, EnIB, EnDA and EnDB (card Y13).
            (Lead::MaxPauth, 0xcf8d_f7ff, 0xf1f0_13df),
        ] {
            // EIS and EOS keep the value of our reset: one.
            let (mask, fixed) = lead.write_mask(row("SCTLR_EL1")).unwrap();
            assert_eq!(mask, sctlr | sysreg::sctlr::DSSBS, "{}", lead.name());
            assert_eq!(fixed & (1 << 23 | 1 << 22 | 1 << 11), 1 << 22 | 1 << 11);
            assert_eq!(lead.write_mask(row("FPCR")), Some((sysreg::FPCR_MASK, 0)));
            assert_eq!(lead.write_mask(row("SPSR_EL1")), Some((spsr, 0)));
            assert_eq!(
                lead.pstate_mask(),
                PSTATE_V8_0 | (spsr as u32 & 0x01c0_1000)
            );
            // A register that the model stores whole is not masked.
            assert_eq!(lead.write_mask(row("TPIDR_EL1")), None);
            assert_eq!(lead.compare_mask(Some(row("TPIDR_EL1"))), u64::MAX);
            assert_eq!(lead.compare_mask(None), u64::MAX);
        }
    }

    #[test]
    fn max_bti_is_max_with_btype_and_bt0_bt1_in_the_mask() {
        let row = |name: &str| sysreg::index(name);
        assert_eq!(Lead::MaxBti.cpu(), Lead::Max.cpu());
        assert_eq!(Lead::MaxBti.probe_text(), Lead::Max.probe_text());
        assert_eq!(Lead::MaxBti.model().name, "vmlab-v8.5-bti");
        assert_eq!(Lead::MaxBti.pstate_mask(), Lead::Max.pstate_mask() | 0xc00);
        let (bti, _) = Lead::MaxBti.write_mask(row("SCTLR_EL1")).unwrap();
        let (max, _) = Lead::Max.write_mask(row("SCTLR_EL1")).unwrap();
        assert_eq!(bti, max | sysreg::sctlr::BT0 | sysreg::sctlr::BT1);
        let (spsr, _) = Lead::MaxBti.write_mask(row("SPSR_EL1")).unwrap();
        assert_eq!(spsr & 0xc00, 0xc00);
        assert!(Lead::MaxBti.profile().extensions.contains(Extensions::BTI));
        assert!(!Lead::Max.profile().extensions.contains(Extensions::BTI));
        // The T3 words of `max` are those of `max-bti`.
        let abs = 0x5ac0_2000;
        assert_eq!(Lead::MaxBti.outside(abs), Lead::Max.outside(abs));
    }

    #[test]
    fn a_stream_for_a_later_leader_writes_inside_the_mask_and_names_no_register_of_t5() {
        use crate::oracle::asm::{self, reg};
        use crate::oracle::stream::Generator;
        for lead in [Lead::NeoverseN1, Lead::Max, Lead::MaxPauth] {
            let mut generator = Generator::new(7);
            generator.lead = lead;
            let words = generator.system_image(0x4200_0000, 20_000);
            let (mut writes, mut named) = (0, 0);
            for (at, word) in words.iter().enumerate() {
                // MRS and MSR of a register.
                if word & 0xffd0_0000 == 0xd510_0000 {
                    assert!(lead.agreed((word >> 5) as u16), "{word:08x}");
                    named += 1;
                }
                // Every write of SCTLR_EL1 takes the mask and our RES1 bits.
                if word & !31 == asm::msr(reg::SCTLR_EL1, 0) {
                    let rt = word & 31;
                    assert_eq!(words[at - 1], asm::orr(rt, rt, 17), "{at}");
                    assert_eq!(words[at - 6], asm::and(rt, rt, 17), "{at}");
                    writes += 1;
                }
            }
            assert!(writes > 3 && named > 1000, "{writes} {named}");
        }
        // The leader of phase 3d keeps its streams as they were.
        let mut plain = Generator::new(7);
        let words = plain.system_image(0x4200_0000, 2000);
        assert!(!words.iter().any(|word| *word == asm::and(16, 16, 17)));
    }

    #[test]
    fn a_write_outside_the_mask_and_a_return_to_aarch32_are_not_followed() {
        use crate::oracle::asm;
        let state = State::reset_as(0, &sysreg::V8_5);
        let msr = asm::msr(ROWS[sysreg::index("SCTLR_EL1")].encoding, 3);
        let mut x = [0u64; 31];
        // TIDCP, which QEMU's `max` acts on, and the model does not have.
        x[3] = 1 << 63 | 0x00c0_0800;
        assert!(Lead::Max.unfollowed(msr, &x, &state).is_some());
        assert!(Lead::NeoverseN1.unfollowed(msr, &x, &state).is_some());
        assert_eq!(Lead::CortexA53.unfollowed(msr, &x, &state), None);
        // The bits of the model, with our RES1 bits.
        x[3] = 0x0005_1005 | 0x00c0_0800;
        assert_eq!(Lead::Max.unfollowed(msr, &x, &state), None);
        // A cleared EIS is a bit outside the mask too. SPAN is inside, for
        // a model with PAN (card Y6).
        x[3] = 0x0080_0800;
        assert!(Lead::Max.unfollowed(msr, &x, &state).is_some());
        x[3] = 0x0040_0800;
        assert_eq!(Lead::Max.unfollowed(msr, &x, &state), None);
        // SPSR_EL1 takes what an exception saved.
        let spsr = asm::msr(ROWS[sysreg::index("SPSR_EL1")].encoding, 3);
        x[3] = 0x405;
        assert_eq!(Lead::Max.unfollowed(spsr, &x, &state), None);
        // An exception return to AArch32 at EL1, which only `max` has.
        let mut state = state;
        state.system.regs[sysreg::reg::SPSR_EL1] = 0x13;
        assert!(Lead::Max.unfollowed(asm::ERET, &x, &state).is_some());
        assert_eq!(Lead::NeoverseN1.unfollowed(asm::ERET, &x, &state), None);
    }

    #[test]
    fn t3_names_a_word_of_a_feature_outside_the_model() {
        // EOR3 (SHA3) is in the decoder, in `vmlab-v8.5` since card Y8, and
        // not in the model of `neoverse-n1`.
        let eor3 = 0xce02_0c20;
        assert!(decode_for(eor3, Features::SET_3D).is_none());
        assert_eq!(Lead::Max.outside(eor3), None);
        assert!(Lead::NeoverseN1.outside(eor3).unwrap().contains("SHA3"));
        assert_eq!(Lead::CortexA53.outside(eor3), None);
        // CAS (LSE) is in the model since card Y4.
        let cas = 0x88a0_7c41;
        assert!(decode_for(cas, Features::SET_3D).is_none());
        assert_eq!(Lead::Max.outside(cas), None);
        assert_eq!(Lead::NeoverseN1.outside(cas), None);
        // ABS (CSSC) is in no set: only against `max`.
        let abs = 0x5ac0_2000;
        assert!(Lead::Max.outside(abs).unwrap().contains("CSSC"));
        assert_eq!(Lead::NeoverseN1.outside(abs), None);
        // A word of the model, and a word of no record.
        assert_eq!(Lead::Max.outside(0x8b02_0020), None);
        assert_eq!(Lead::Max.outside(0x0000_ffff), None);
    }

    /// T5: every encoding where our CPU answers otherwise than a leader has
    /// a reason, and the counts are pinned, so that a change shows.
    #[test]
    fn every_register_that_answers_otherwise_has_its_reason() {
        let mut found = Vec::new();
        for lead in [Lead::NeoverseN1, Lead::Max] {
            let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
            for (encoding, name) in lead.excluded() {
                let why = lead
                    .why(*encoding)
                    .unwrap_or_else(|| panic!("{}: no reason for {name}", lead.name()));
                *counts.entry(why).or_default() += 1;
            }
            found.push(
                [WHY_LEFT_OUT, WHY_LATER, WHY_ID].map(|why| counts.get(why).copied().unwrap_or(0)),
            );
        }
        // Card Y6 took PAN, UAO, ERRIDR_EL1 and DISR_EL1 out of the second
        // column for both, and IDS 28 encodings of the ID space out of the
        // third for `max`, after card Y3 left 28, 16, 0 and 28, 156, 68.
        assert_eq!(found, [[28, 12, 0], [28, 152, 40]]);
    }

    #[test]
    fn under_the_mask_the_writable_registers_of_the_model_agree() {
        // What the streams write: every stored row that the model writes is
        // agreed by both leaders, so T4 leaves it in the streams.
        for lead in [Lead::NeoverseN1, Lead::Max] {
            for name in [
                "SCTLR_EL1",
                "TCR_EL1",
                "MAIR_EL1",
                "VBAR_EL1",
                "SPSR_EL1",
                "ELR_EL1",
                "TPIDR_EL1",
                "CPACR_EL1",
                "FPCR",
                "CNTFRQ_EL0",
            ] {
                assert!(
                    lead.agreed(ROWS[sysreg::index(name)].encoding),
                    "{}: {name}",
                    lead.name()
                );
            }
        }
    }
}
