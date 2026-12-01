//! The instruction lockstep against QEMU for a group of format classes
//! (DESIGN.md O3). `just tcg-a64-lockstep` in `hv/` builds the plugin and
//! runs this.
//!
//! Usage:
//!   a64_lockstep --plugin <a64lock.so> --dir <scratch directory>
//!       [--qemu <binary>] [--seed S] [--per-class N] [--group NAME]
//!       [--encodings <trace.txt>]... [--corpus-out <file>] [--samples N]
//!       [--executed-corpus <file>]
//!       [--probe <hex word>,<hex word>...] [--probe-offset <hex>]
//!       [--leader cortex-a53|neoverse-n1|max|max-pauth|max-bti]
//!
//! Two phases. The random phase runs rounds of random instructions until
//! each format class of the group has `--per-class` instructions that both
//! sides ran from the same registers to the same registers. The executed
//! phase runs each distinct encoding of the group from the traces of the
//! template boots (`measure/a64trace.c` of the design card), each that the
//! leader's model decodes. The first difference stops the run with exit
//! code 1. `--executed-corpus` writes one corpus entry for each distinct
//! executed encoding that the 3d CPU does not decode (T7 of
//! phase-aarch64-v8x, card Y9), with any leader.
//!
//! The group `system` (card C6) runs streams of system instructions with a
//! vector table: both sides take the exceptions, change the level and
//! return. Each of its rounds starts from a reset of both sides, and also
//! compares the system registers of `oracle::compared` before every
//! instruction, among them ESR_EL1, FAR_EL1, ELR_EL1 and SPSR_EL1.
//!
//! The group `fp` (card C4) also loads and compares V0 to V31, FPSR and
//! FPCR. Its rounds are short, because FPSR only collects: after a few
//! instructions most of its bits are set, and an instruction that sets one
//! more or one less no longer shows.
//! The groups `simd`, `crypto` and `c7` (card C7) run as `fp` does, from
//! vector registers whose lanes hold the ends of each integer range, shift
//! amounts and FP values.
//! The group `loadstore` runs another way, because its instructions work on
//! memory and on the vector registers. QEMU first runs a prelude that turns
//! the FP and vector registers on and the stack pointer alignment check
//! off. The plugin gives the vector registers with each record. A round is
//! a short straight run of instructions on registers that point into a
//! window of data, and it ends at the first access that the memory does not
//! hold, or at the zero word behind the image. The memory writes and the
//! vector registers are compared after every instruction.
//!
//! The group `atomic` (card Y4 of phase-aarch64-v8x, also `y4`) runs the
//! four format classes of the LSE atomics as `loadstore` runs its own, for
//! a leader that has them (`neoverse-n1` or `max`). The report counts the
//! compares and swaps that wrote and those that found another value.
//!
//! The group `el2` (card Z4 of phase asahi, E8) runs the streams of
//! `system` at EL2 with HCR_EL2.E2H and TGE set, our core as
//! `vmlab-v8.5-el2` against `max` on `virt,virtualization=on`
//! (`oracle/system/el2.rs`), and also compares the registers of EL2.
//!
//! The group `el2-mmu` runs the streams of `mmu` at EL2 in the regime
//! EL2&0 the same way, with `TLBI` and `AT` of EL2 among them.
//!
//! The group `el2-s2` (card Z20 of phase asahi, E9) runs the streams of
//! `mmu` at EL1 under stage 2: a prelude at EL2 makes random tables of
//! stage 2 and turns stage 2 and random traps of HCR_EL2 on, and the
//! faults of stage 2 go to a vector table of EL2 (`oracle/translate.rs`).
//!
//! The group `bti` (card Y14 of phase-aarch64-v8x) runs the streams of
//! `mmu` for the leader `max-bti`: QEMU's `max` as for `max`, and our
//! core as `vmlab-v8.5-bti`. Its descriptors set GP, its `RET` page holds
//! landing pads, its calls are `BLR` and `BR` from X16, X17 and other
//! registers, and its SCTLR_EL1 sets BT0 and BT1; PSTATE.BTYPE is compared
//! in PSTATE and in SPSR_EL1.
//!
//! The group `mmu` (card C8) runs streams with the MMU on, over random
//! translation tables for the 4K and the 64K granule (`oracle/translate.rs`):
//! loads, stores and calls at addresses that the tables map, do not map or
//! map without the permission, address translation instructions, `DC ZVA`,
//! cache and TLB operations. It follows as `system` does, and also compares
//! the memory writes. The group `walk` runs the same streams for the 16K and
//! the 64K granule against QEMU's `-cpu max`, inside what an Armv8.0 walk
//! and the walk of that CPU agree on.
//!
//! `--leader` picks the CPU of QEMU (card Y2 of phase-aarch64-v8x, T1 and
//! T2): `cortex-a53`, the leader of phase 3d and the default, `neoverse-n1`,
//! which our core follows as `QEMU_NEOVERSE_N1`, or `max` without SVE, SME
//! and pointer authentication, which our core follows as the model
//! `vmlab-v8.5`. Against the two later CPUs the system registers, PSTATE and
//! FPCR are compared under the mask of the model, and the streams write
//! inside it (T4). The registers where the leader and the model answer
//! otherwise stay out of the streams (T5), and against `max` a word of a
//! feature outside the model may be undefined on our side only (T3). The
//! report prints the mask, the registers left out and those words.
//!
//! `--probe` runs each given word alone, as the executed phase of the group
//! does, and prints how its round ended. Words joined by `+` run one after
//! the other in one round, with the registers made for the first of them.
//! It is for a question to QEMU about one encoding, and it compares
//! nothing else. `--probe-offset` moves the
//! base register and the stack pointer of a probe by that many bytes.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;
use vmlab_hv_tcg::FlatMemory;
use vmlab_hv_tcg_aarch64::lift::{
    ATOMIC_FORMATS, BRANCH_FORMATS, CRYPTO_FORMATS, FLAG_FORMATS, FP_FORMATS, IMMEDIATE_FORMATS,
    LIFTED_FORMATS, LOAD_STORE_FORMATS, REGISTER_FORMATS, SHA3_FORMATS, SIMD_FORMATS,
    V8X_LOAD_FORMATS, V8X_SIMD_FORMATS,
};
use vmlab_hv_tcg_aarch64::oracle::corpus::Entry;
use vmlab_hv_tcg_aarch64::oracle::follow::{End, Follower, Outcome, Round, Verified};
use vmlab_hv_tcg_aarch64::oracle::lead::Lead;
use vmlab_hv_tcg_aarch64::oracle::leader::{Leader, Options, RAM_BASE};
use vmlab_hv_tcg_aarch64::oracle::stream::{
    Generator, Rng, executed_encodings, records_for, records_of,
};
use vmlab_hv_tcg_aarch64::oracle::system::{
    STREAM_FORMATS, TABLE_BYTES, directed, el2, vector_table,
};
use vmlab_hv_tcg_aarch64::oracle::translate::{self, Layout, Profile};
use vmlab_hv_tcg_aarch64::oracle::{CPSR_EL1H, Compared, Core, Vectors, asm, compared};
use vmlab_hv_tcg_aarch64::sysreg;
use vmlab_hv_tcg_aarch64::{Cpu, Features, FormatClass, Record, State, decode};

type Failure = Box<dyn std::error::Error>;

const RAM_MIB: u32 = 64;
/// The image sits in the middle of the RAM, so that a branch of up to 32 MiB
/// in either direction stays in memory.
const IMAGE_BASE: u64 = RAM_BASE + 32 * 1024 * 1024;
/// Instructions in the image of a random round.
const IMAGE_WORDS: usize = 1024;
/// Instructions in the image of a random round of loads and stores. A
/// round ends at the first access outside the memory, so a long image is
/// made for nothing.
const MEMORY_IMAGE_WORDS: usize = 48;
/// The data that the loads and stores work on: 64 KiB, 1 MiB above the
/// image. Every offset of an instruction from a pointer into it stays in
/// the RAM.
const WINDOW: (u64, u64) = (IMAGE_BASE + 0x10_0000, 0x1_0000);

/// What QEMU runs before the first round of loads and stores, which the
/// gdbstub cannot set: `CPACR_EL1.FPEN` on, so that an FP or vector
/// instruction does not trap, and `SCTLR_EL1.SA` and `SA0` off, so that a
/// stack pointer that is not a multiple of 16 is a base like another. Our
/// side has neither register yet (card C6) and behaves that way.
const PRELUDE: [u32; 7] = [
    0xd2a0_0600, // movz x0, #0x30, lsl #16
    0xd518_1040, // msr cpacr_el1, x0
    0xd538_1000, // mrs x0, sctlr_el1
    0xd280_0301, // movz x1, #0x18
    0x8a21_0000, // bic x0, x0, x1
    0xd518_1000, // msr sctlr_el1, x0
    0xd503_3fdf, // isb
];
/// The same for a group that compares FPSR.
const FP_IMAGE_WORDS: usize = 12;
/// Instructions in the stream of a system round, and the most that a round
/// follows: the handlers run many more than the stream holds.
const SYSTEM_IMAGE_WORDS: usize = 400;
const SYSTEM_BUDGET: u64 = 3000;
/// Items in the stream of a round with the MMU on, and the most
/// instructions that a round follows.
const TRANSLATED_ITEMS: usize = 260;
const TRANSLATED_BUDGET: u64 = 6000;

/// Records of a group's classes that no model has and that both sides take
/// as Undefined, so that no round verifies them: `MSR SVCR*` of SME, in the
/// class of AXFLAG and XAFLAG (group flags, card Y3).
const UNDEFINED_BY_DECISION: [&str; 1] = ["MSRpstatesvcrImm1"];

/// A group that runs streams with the MMU on, and is not the walk test.
fn translated_group(name: &str) -> bool {
    matches!(name, "mmu" | "c8" | "el2-mmu" | "el2-s2" | "bti")
}

fn group(name: &str) -> Result<Vec<FormatClass>, Failure> {
    Ok(match name {
        "dp-immediate" => IMMEDIATE_FORMATS.to_vec(),
        "branch" => BRANCH_FORMATS.to_vec(),
        "c1" => [IMMEDIATE_FORMATS.as_slice(), BRANCH_FORMATS.as_slice()].concat(),
        "dp-register" | "c2" => REGISTER_FORMATS.to_vec(),
        "fp" => FP_FORMATS.to_vec(),
        "all" => LIFTED_FORMATS.to_vec(),
        "loadstore" => LOAD_STORE_FORMATS.to_vec(),
        "atomic" | "y4" => ATOMIC_FORMATS.to_vec(),
        "system" | "c6" => STREAM_FORMATS.to_vec(),
        // Card Z4 of phase asahi (E8): the streams of `system` at EL2 with
        // E2H and TGE, on `virt,virtualization=on`.
        "el2" => STREAM_FORMATS.to_vec(),
        // Card Y13 of phase-aarch64-v8x: the streams of `system` with the
        // PAC instructions, against `max-pauth`.
        "pauth" | "y13" => vmlab_hv_tcg_aarch64::oracle::system::pauth::formats(),
        "mmu" | "c8" | "walk" | "el2-mmu" | "el2-s2" | "bti" => vec![FormatClass::SystemXtI],
        "simd" => SIMD_FORMATS.to_vec(),
        "crypto" => CRYPTO_FORMATS.to_vec(),
        "c7" => [SIMD_FORMATS.as_slice(), CRYPTO_FORMATS.as_slice()].concat(),
        // Card Y3 of phase-aarch64-v8x: the ordered loads and stores of LOR,
        // LRCPC and LRCPC2 with the classes of LDAR, STLR and LDUR that they
        // share, run as the group loadstore; the flag manipulation and SB
        // with the conditional branch and select that read the flags.
        "ordered" => {
            use FormatClass::*;
            [
                [LoadAcquire, StoreRelease, BaseLoadStoreUnscale].as_slice(),
                V8X_LOAD_FORMATS.as_slice(),
            ]
            .concat()
        }
        "flags" => [
            FLAG_FORMATS.as_slice(),
            [FormatClass::BranchCond, FormatClass::BaseCondSelect].as_slice(),
        ]
        .concat(),
        // The AdvSIMD classes of RDM, DotProd, FHM and FCMA, and those of
        // SHA3 and SHA512 (card Y8 of phase-aarch64-v8x). Half precision is
        // in the classes of `fp` and `simd`, against a leader whose model
        // has it.
        "v8x-simd" => V8X_SIMD_FORMATS.to_vec(),
        "sha3" => SHA3_FORMATS.to_vec(),
        "y8" => [V8X_SIMD_FORMATS.as_slice(), SHA3_FORMATS.as_slice()].concat(),
        // One format class of AdvSIMD or crypto by its name, for a longer
        // run of a class with many records.
        other
            if SIMD_FORMATS
                .iter()
                .chain(&CRYPTO_FORMATS)
                .any(|format| format.name() == other) =>
        {
            SIMD_FORMATS
                .iter()
                .chain(&CRYPTO_FORMATS)
                .copied()
                .filter(|format| format.name() == other)
                .collect()
        }
        other => {
            return Err(format!(
                "the group {other} is not known: dp-immediate, branch, c1, dp-register, c2, fp, all, loadstore, ordered, flags, atomic, y4, system, c6, el2, el2-mmu, el2-s2, mmu, c8, walk, simd, crypto, c7, v8x-simd, sha3, y8, pauth, y13, or one format class of c7 by its name"
            )
            .into());
        }
    })
}

#[derive(Default)]
struct Counts {
    rounds: u64,
    verified: BTreeMap<Record, u64>,
    /// The distinct encodings among the verified instructions.
    distinct: BTreeMap<Record, std::collections::HashSet<u32>>,
    ends: BTreeMap<String, u64>,
    /// By the record, and for `MRS` and `MSR` of a register with a row by
    /// the register too.
    samples: BTreeMap<(Record, u16), Vec<Entry>>,
    /// Instructions that were verified and cannot be replayed without QEMU:
    /// counter reads and host calls.
    led: u64,
    /// The classes whose instructions are sampled. Empty: all. A system
    /// stream also holds instructions of the earlier groups, which have
    /// their own corpus.
    sampled: Vec<FormatClass>,
    /// The system registers that a system round compares.
    compared: Vec<Compared>,
    /// Corpus entries kept per record.
    keep: usize,
    /// The sets of the CPU that the streams are for: the records of a
    /// class that a round can verify (card Y3).
    features: Option<Features>,
    /// A corpus entry holds the vector registers that its instruction can
    /// name or that it changed, and zero for the others. Without this it
    /// holds all of them.
    few_vectors: bool,
    /// How many instructions each key of `samples` has seen, where a key is
    /// not a record.
    sample_counts: BTreeMap<(Record, u16), u64>,
    /// Exclusive stores that wrote, and that did not.
    exclusive_wrote: u64,
    exclusive_failed: u64,
    /// `CAS` and `CASP` that wrote, and that found another value.
    compare_wrote: u64,
    compare_failed: u64,
    /// Verified instructions that wrote memory, and the bytes.
    stores: u64,
    stored_bytes: u64,
    /// The rounds have the MMU on: the first address of the vector table
    /// and the place of ESR_EL1 among the compared registers. A sample is
    /// then kept for each format class and each kind of exception.
    translated: Option<(u64, usize)>,
    /// The group `el2-s2` (card Z20 of phase asahi, E9): the vector table
    /// of EL2 follows that of EL1, and the position of ESR_EL2 among the
    /// compared registers, for the exceptions that EL2 takes.
    stage2_esr: Option<usize>,
    /// Verified instructions that took an exception, by ESR_EL1 without the
    /// bits of the instruction: the class and the low byte.
    syndromes: BTreeMap<u64, u64>,
    /// Verified accesses of the system state that only some models have
    /// (card Y3): `MRS` and `MSR` of a row with an ID field, and `MSR
    /// SSBS, #imm` and `MSR DIT, #imm`, by name.
    later_state: BTreeMap<String, u64>,
    /// `--executed-corpus` (T7 of phase-aarch64-v8x, card Y9): the file,
    /// and one entry for each distinct executed encoding that the 3d CPU
    /// does not decode, from the executed phase only.
    executed_corpus: Option<(String, BTreeMap<u32, Entry>)>,
    /// The executed phase runs.
    executed_phase: bool,
}

/// How many of `executed` the model of `features` decodes and the 3d CPU
/// does not: the executed encodings of the later sets (T7), printed so that
/// a run says how many of them its group took.
fn later_sets(executed: &[u32], features: Features) {
    let later = executed
        .iter()
        .filter(|word| {
            vmlab_hv_tcg_aarch64::decode_for(**word, Features::SET_3D).is_none()
                && vmlab_hv_tcg_aarch64::decode_for(**word, features).is_some()
        })
        .count();
    println!("executed encodings of the sets after Armv8.0 that the leader's model has: {later}");
}

/// The name of a register of the rows with an ID field, or of a PSTATE
/// field of card Y3, that the word reads or writes.
fn later_state(encoding: u32) -> Option<String> {
    match encoding & 0xffff_f0ff {
        0xd503_403f => return Some("MSR SSBS, #imm".into()),
        0xd503_405f => return Some("MSR DIT, #imm".into()),
        _ => {}
    }
    if encoding & 0xffd0_0000 != 0xd510_0000 {
        return None;
    }
    let row = sysreg::find((encoding >> 5) as u16)?;
    let info = &sysreg::ROWS[row];
    let verb = if encoding & (1 << 21) != 0 {
        "MRS"
    } else {
        "MSR"
    };
    info.requires.map(|_| format!("{verb} {}", info.name))
}

/// The key of the samples of an instruction, and how many are kept of the
/// `keep` of a record.
fn sample_key(record: Record, encoding: u32, keep: usize) -> ((Record, u16), usize) {
    if matches!(record, Record::MRS | Record::MSR) {
        let register = (encoding >> 5) as u16;
        if sysreg::find(register).is_some() {
            return ((record, register), 1);
        }
    }
    ((record, 0), keep)
}

/// The corpus entry of a verified instruction. `few_vectors`: the entry
/// holds the vector registers that the instruction can name and every one
/// that it changed, and a replay starts the others at zero.
fn entry(item: &Verified, few_vectors: bool) -> Entry {
    let mut entry = Entry::core(item.encoding, item.before, item.after);
    for access in &item.accesses {
        let bytes = access.value.to_le_bytes()[..usize::from(access.bytes)].to_vec();
        if access.write {
            entry.writes.push((access.address, bytes));
        } else {
            entry.reads.push((access.address, bytes));
        }
    }
    let Some((before, after)) = &item.vectors else {
        return entry;
    };
    if !few_vectors {
        entry.vectors = item.vectors;
        return entry;
    }
    let has_field = |name: &str| vmlab_hv_tcg_aarch64::field(item.record, name, 0).is_some();
    let format = item.record.info().format;
    // An AdvSIMD or crypto instruction names Rd, Rn, Rm and, for a table,
    // the three registers after Rn.
    let lanes = is_lanes(format);
    let vector_data = lanes || has_field("vt") || item.encoding & (1 << 26) != 0;
    let first = item.encoding & 31;
    let second = (item.encoding >> 10) & 31;
    let (rn, rm) = ((item.encoding >> 5) & 31, (item.encoding >> 16) & 31);
    let mut kept = (
        Vectors {
            v: [0; 32],
            ..*before
        },
        Vectors {
            v: [0; 32],
            ..*after
        },
    );
    let mut any = before.fpsr != 0 || before.fpcr != 0 || after.fpsr != 0 || after.fpcr != 0;
    for n in 0..32usize {
        let named = vector_data
            && ((n as u32).wrapping_sub(first) & 31 < 4
                || n as u32 == second
                // An indexed form of 16-bit lanes has four bits of Rm.
                || (lanes
                    && ((n as u32).wrapping_sub(rn) & 31 < 4
                        || n as u32 == rm
                        || n as u32 == rm & 15)));
        if before.v[n] != after.v[n] || (named && before.v[n] != 0) {
            kept.0.v[n] = before.v[n];
            kept.1.v[n] = after.v[n];
            any = true;
        }
    }
    entry.vectors = any.then_some(kept);
    entry
}

/// A format class of AdvSIMD or crypto, whose rounds start from vector
/// registers made for lanes.
fn is_lanes(format: FormatClass) -> bool {
    SIMD_FORMATS.contains(&format)
        || CRYPTO_FORMATS.contains(&format)
        || V8X_SIMD_FORMATS.contains(&format)
        || SHA3_FORMATS.contains(&format)
}

fn is_exclusive_store(record: Record) -> bool {
    matches!(
        record.info().format,
        FormatClass::StoreExclusive | FormatClass::StoreExclusivePair
    )
}

impl Counts {
    fn add(&mut self, rng: &mut Rng, verified: &[Verified]) {
        for item in verified {
            self.distinct
                .entry(item.record)
                .or_default()
                .insert(item.encoding);
            let count = self.verified.entry(item.record).or_default();
            *count += 1;
            if let Some(name) = later_state(item.encoding) {
                *self.later_state.entry(name).or_default() += 1;
            }
            let wrote: u64 = item
                .accesses
                .iter()
                .filter(|access| access.write)
                .map(|access| u64::from(access.bytes))
                .sum();
            self.stores += u64::from(wrote != 0);
            self.stored_bytes += wrote;
            if is_exclusive_store(item.record) {
                if wrote != 0 {
                    self.exclusive_wrote += 1;
                    // The store wrote because of the exclusive load before
                    // it. Alone, as the corpus replays it, it does not.
                    continue;
                }
                self.exclusive_failed += 1;
            }
            if matches!(
                item.record.info().format,
                FormatClass::BaseCAS | FormatClass::BaseCASP
            ) {
                if wrote != 0 {
                    self.compare_wrote += 1;
                } else {
                    self.compare_failed += 1;
                }
            }
            if !item.replayable {
                self.led += 1;
                continue;
            }
            if !self.sampled.is_empty() && !self.sampled.contains(&item.record.info().format) {
                continue;
            }
            // An instruction of a system round has its system registers.
            let make = |item: &Verified| match item.system {
                Some(_) => Entry::of(item, &self.compared),
                None => entry(item, self.few_vectors),
            };
            if self.executed_phase
                && vmlab_hv_tcg_aarch64::decode_for(item.encoding, Features::SET_3D).is_none()
                && let Some((_, entries)) = &mut self.executed_corpus
                && !entries.contains_key(&item.encoding)
            {
                let made = make(item);
                entries.insert(item.encoding, made);
            }
            // Reservoir sampling: each instruction of a record has the same
            // chance to be one of its samples.
            let (key, keep) = match self.translated {
                None => sample_key(item.record, item.encoding, self.keep),
                Some((table, esr)) => {
                    // An exception leaves the stream for an entry of the
                    // vector table.
                    let to = item.after.pc;
                    let tables = if self.stage2_esr.is_some() { 2 } else { 1 };
                    let taken = (table..table + tables * translate::VECTORS_BYTES).contains(&to)
                        && to & 0x7f == 0
                        && item.before.pc.wrapping_add(4) != to;
                    let esr = match self.stage2_esr {
                        Some(el2) if to >= table + translate::VECTORS_BYTES => el2,
                        _ => esr,
                    };
                    let outcome = match (&item.system, taken) {
                        (Some((_, after)), true) => {
                            let syndrome = after[esr] & 0xfc00_00ff;
                            *self.syndromes.entry(syndrome).or_default() += 1;
                            (syndrome >> 18) as u16 | syndrome as u16 & 0xff
                        }
                        _ => 0,
                    };
                    // One sample for each outcome of a load or a store, of
                    // a system operation, and of everything else.
                    let format = item.record.info().format;
                    let kind = if LOAD_STORE_FORMATS.contains(&format) {
                        FormatClass::BaseLoadStoreUI
                    } else if matches!(format, FormatClass::SystemXtI | FormatClass::SystemLXtI) {
                        FormatClass::SystemXtI
                    } else {
                        FormatClass::ADRI
                    };
                    ((records_of(kind)[0], outcome), self.keep)
                }
            };
            let seen = if self.translated.is_some() {
                let seen = self.sample_counts.entry(key).or_default();
                *seen += 1;
                *seen
            } else {
                *count
            };
            let samples = self.samples.entry(key).or_default();
            if samples.len() < keep {
                samples.push(make(item));
            } else {
                let slot = rng.below(seen) as usize;
                if slot < keep {
                    samples[slot] = make(item);
                }
            }
        }
    }

    fn of_format(&self, format: FormatClass) -> u64 {
        records_for(format, self.features.unwrap_or(Features::SET_3D))
            .iter()
            .map(|record| self.verified.get(record).copied().unwrap_or(0))
            .sum()
    }

    fn end(&mut self, end: End) {
        let name = match end {
            End::Budget => "budget".to_string(),
            End::Loop => "a loop of the stream".to_string(),
            End::Undefined => "undefined on both sides".to_string(),
            End::FetchAbort => "fetch abort on both sides".to_string(),
            End::PcAlignment => "pc alignment on both sides".to_string(),
            End::OutsideMemory => {
                "a branch out of the mirrored RAM into QEMU's flash or devices".to_string()
            }
            End::StaleCode => {
                "a store into the code of the round, where QEMU runs the old word (not compared)"
                    .to_string()
            }
            End::DataAbort => "a load or store outside the memory on both sides".to_string(),
            End::Alignment => "an access that is not aligned to its size on both sides".to_string(),
            End::Device => {
                "a load or store that reaches QEMU's flash or devices (not compared)".to_string()
            }
            End::Exception => {
                "another exception on both sides, to a vector outside the RAM".to_string()
            }
            End::Unfollowed(why) => format!("not followed: {why}"),
            End::UnliftedException(record) => format!("exception at {} (no lifter)", record.name()),
            End::Unlifted(record) => format!("QEMU ran {} (no lifter)", record.name()),
            End::Outside => {
                "undefined on our side only, a feature outside the model (T3)".to_string()
            }
        };
        *self.ends.entry(name).or_default() += 1;
        self.rounds += 1;
    }
}

struct Run {
    /// The rounds are of loads and stores: after a round in which QEMU ran
    /// ahead of our side, the exclusive monitors are made the same again.
    memory: bool,
    follower: Follower,
    counts: Counts,
    rng: Rng,
}

impl Run {
    /// One round. `Err`: the two sides differed, and the report is printed.
    fn round(&mut self, round: &Round) -> Result<(End, usize), Failure> {
        let outcome = self.follower.run(round)?;
        if self.memory && self.follower.monitor_stale && matches!(outcome, Outcome::Agreed { .. }) {
            self.follower.sync_monitor(IMAGE_BASE, WINDOW.0)?;
        }
        match outcome {
            Outcome::Agreed { end, verified } => {
                self.counts.add(&mut self.rng, &verified);
                self.counts.end(end);
                Ok((end, verified.len()))
            }
            Outcome::Differed {
                difference,
                verified,
            } => {
                self.counts.add(&mut self.rng, &verified);
                eprint!("{difference}");
                // The start of the round, to run it again with `--probe`.
                // A round with the MMU on loads its tables and its data too:
                // the code is the first part.
                let parts = if self.follower.translated {
                    1
                } else {
                    usize::MAX
                };
                for (address, data) in round.memory.iter().take(parts) {
                    let words: Vec<String> = data
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .take((verified.len() + 2).min(if self.follower.translated {
                            0
                        } else {
                            usize::MAX
                        }))
                        .map(|word| format!("{:08x}", u32::from_le_bytes(*word)))
                        .collect();
                    eprintln!("  the round from {address:#x}: {}", words.join("+"));
                }
                if let (Some((encoding, before)), Some(after)) =
                    (difference.instruction, difference.qemu)
                {
                    let vectors = difference
                        .vectors_before
                        .zip(difference.vectors.map(|(_, qemu)| qemu));
                    eprintln!(
                        "  corpus line: {}",
                        Entry {
                            vectors,
                            ..Entry::core(encoding, before, after)
                        }
                        .line()
                    );
                }
                Err("the two sides differ".into())
            }
        }
    }
}

fn start(generator: &mut Generator, pc: u64) -> Core {
    let (x, sp, nzcv) = generator.registers((IMAGE_BASE, IMAGE_WORDS as u64 * 4));
    Core {
        x,
        sp,
        pc,
        cpsr: CPSR_EL1H | u32::from(nzcv) << 28,
    }
}

fn bytes(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

fn main() -> Result<(), Failure> {
    let mut qemu = String::from("qemu-system-aarch64");
    let (mut plugin, mut directory, mut corpus_out) = (None, None, None);
    let (mut seed, mut per_class, mut group_name) = (1u64, 100_000u64, String::from("c1"));
    let mut samples = 3usize;
    let mut probe: Vec<Vec<u32>> = Vec::new();
    let mut probe_offset = 0u64;
    let mut traces = Vec::new();
    let mut executed_corpus: Option<String> = None;
    let mut lead = Lead::CortexA53;
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        let mut value = || arguments.next().ok_or(format!("{argument} needs a value"));
        match argument.as_str() {
            "--qemu" => qemu = value()?,
            "--plugin" => plugin = Some(PathBuf::from(value()?)),
            "--dir" => directory = Some(PathBuf::from(value()?)),
            "--seed" => seed = value()?.parse()?,
            "--per-class" => per_class = value()?.parse()?,
            "--group" => group_name = value()?,
            "--encodings" => traces.push(value()?),
            "--corpus-out" => corpus_out = Some(value()?),
            "--executed-corpus" => executed_corpus = Some(value()?),
            "--samples" => samples = value()?.parse()?,
            "--leader" => {
                let name = value()?;
                lead = Lead::named(&name).ok_or(format!(
                    "the leader {name} is not known: cortex-a53, neoverse-n1, max, max-pauth or max-bti"
                ))?;
            }
            "--probe-offset" => {
                probe_offset = u64::from_str_radix(value()?.trim_start_matches("0x"), 16)?;
            }
            "--probe" => {
                for sequence in value()?.split(',') {
                    let mut words = Vec::new();
                    for word in sequence.split('+') {
                        words.push(u32::from_str_radix(word.trim_start_matches("0x"), 16)?);
                    }
                    probe.push(words);
                }
            }
            other => return Err(format!("unknown argument {other}").into()),
        }
    }
    // A corpus replays as QEMU's cortex-a53, and a word of the LSE atomics
    // as its neoverse-n1 (`corpus::replay`, card Y4).
    let atomic = matches!(group_name.as_str(), "atomic" | "y4");
    if corpus_out.is_some() && lead != Lead::CortexA53 && !(atomic && lead == Lead::NeoverseN1) {
        return Err(
            "a corpus replays as QEMU's cortex-a53, and the group atomic as its neoverse-n1: no --corpus-out with another leader".into(),
        );
    }
    let plugin = plugin.ok_or("give --plugin <a64lock.so>")?;
    let directory = directory.ok_or("give --dir <scratch directory>")?;
    // A class without a record of the leader's model is no part of the
    // group for it (card Y3).
    let formats: Vec<FormatClass> = group(&group_name)?
        .into_iter()
        .filter(|format| !records_for(*format, lead.model().features).is_empty())
        .collect();
    if formats.is_empty() {
        return Err(format!(
            "the group {group_name} has no record of {}",
            lead.model().name
        )
        .into());
    }
    let started = Instant::now();
    // A group of FP instructions compares the vector and FP registers.
    // A group of AdvSIMD or crypto instructions does too, from vector
    // registers that are made for lanes.
    let lanes = formats.iter().any(|format| is_lanes(*format));
    let vectors = lanes || formats.iter().any(|format| FP_FORMATS.contains(format));
    let start_vectors = |generator: &mut Generator| {
        if lanes {
            generator.simd_vectors()
        } else {
            generator.vectors()
        }
    };
    let image_words = if vectors { FP_IMAGE_WORDS } else { IMAGE_WORDS };

    // The group of the loads and stores compares them too, and its rounds
    // work on memory.
    let memory_group = matches!(
        group_name.as_str(),
        "loadstore" | "ordered" | "atomic" | "y4"
    );
    // A group with the MMU on runs as a group of system instructions, with
    // its own streams. The walk test of card C8 runs against another CPU of
    // QEMU. With the leader `max` the group walk runs `vmlab-v8.5` on the
    // 16K granule alone (K4 and K5 of phase-aarch64-v8x, card Y7), under
    // the rules of that leader (T2 to T5).
    let walk = group_name == "walk" && lead == Lead::CortexA53;
    let walk_16k = group_name == "walk" && lead == Lead::Max;
    if group_name == "walk" && !walk && !walk_16k {
        return Err(
            "the group walk runs with max as the CPU of card C8, or with the leader max".into(),
        );
    }
    if (group_name == "bti") != (lead == Lead::MaxBti) && translated_group(&group_name) {
        return Err("the group bti runs with the leader max-bti, and max-bti runs no other group with the MMU on".into());
    }
    let translated = walk || walk_16k || translated_group(&group_name);
    // A group of system instructions also compares the system registers, and
    // its streams hold FP instructions too.
    let pauth = matches!(group_name.as_str(), "pauth" | "y13");
    if pauth && lead != Lead::MaxPauth {
        return Err("the group pauth runs with the leader max-pauth".into());
    }
    let system = formats == STREAM_FORMATS || translated || pauth;
    // The group `el2` (card Z4 of phase asahi, E8) runs `vmlab-v8.5-el2`
    // at EL2 against `max` with `virtualization=on`.
    let el2 = matches!(group_name.as_str(), "el2" | "el2-mmu" | "el2-s2");
    // The group `el2-s2` (card Z20 of phase asahi, E9) runs the streams of
    // `mmu` at EL1 under stage 2, from a prelude at EL2.
    let stage2 = group_name == "el2-s2";
    if el2 && lead != Lead::Max {
        return Err("the group el2 runs with the leader max".into());
    }
    let mut compared = if el2 {
        let mut list = el2::compared();
        list.push(Compared {
            qemu: "SP_EL2",
            row: None,
        });
        list
    } else if system {
        compared()
    } else {
        Vec::new()
    };
    if walk {
        // QEMU's `max` is a later CPU than ours: its control registers hold
        // other bits. The registers of a fault and of a translation are
        // what the walk test is about.
        compared.retain(|register| {
            matches!(
                register.qemu,
                "ESR_EL1"
                    | "FAR_EL1"
                    | "ELR_EL1"
                    | "SPSR_EL1"
                    | "PAR_EL1"
                    | "TTBR0_EL1"
                    | "TTBR1_EL1"
                    | "MAIR_EL1"
                    | "VBAR_EL1"
                    | "SP_EL0"
                    | "SP_EL1"
            )
        });
    }
    let mut leader = if system {
        let options = Options {
            vectors: true,
            system: compared
                .iter()
                .map(|register| register.qemu.to_string())
                .collect(),
            names: None,
            // Without SVE and SME the plugin API offers V0 to V31 by the
            // names that the plugin asks for.
            cpu: if walk {
                Some("max,sve=off,sme=off".to_string())
            } else {
                lead.cpu().map(str::to_string)
            },
            machine: el2.then(|| el2::MACHINE.to_string()),
        };
        let mut leader = Leader::start_options(&qemu, &plugin, &directory, RAM_MIB, &options)?;
        // The streams have their own vector table.
        leader.clear_vector_break()?;
        leader
    } else {
        let options = Options {
            vectors: vectors || memory_group,
            cpu: lead.cpu().map(str::to_string),
            ..Options::default()
        };
        Leader::start_options(&qemu, &plugin, &directory, RAM_MIB, &options)?
    };
    if memory_group {
        leader.prelude(IMAGE_BASE, &PRELUDE)?;
    }
    // Our memory starts as a copy of the RAM of QEMU.
    let ram = leader.memory(RAM_BASE, RAM_MIB as usize * 1024 * 1024)?;
    let memory = FlatMemory::new(RAM_BASE, ram);
    let cpu = Cpu::new(memory, State::reset(RAM_BASE));
    // K1 of 3e DESIGN.md: with `VMLAB_HV_JIT=1` every instruction runs as
    // a compiled block of one instruction.
    if let Some(error) = &cpu.jit_error {
        return Err(format!("VMLAB_HV_JIT: {error}").into());
    }
    println!("JIT: {}", if cpu.jit_enabled() { "on" } else { "off" });
    let mut follower = Follower::new(leader, cpu);
    follower.compared = compared.clone();
    follower.translated = translated;
    follower.model = lead.model();
    follower.lead = lead;
    follower.pstate_mask = lead.pstate_mask();
    if el2 {
        follower.model = &sysreg::V8_5_EL2;
    }
    if walk {
        follower.model = &sysreg::QEMU_MAX_WALK;
        // N, Z, C and V, IL, D, A, I and F, the level and the stack
        // pointer: the bits of PSTATE that an Armv8.0 CPU has.
        follower.pstate_mask = 0xf010_03cf;
    }
    let esr = compared
        .iter()
        .position(|register| register.qemu == if el2 { "ESR_EL2" } else { "ESR_EL1" })
        .unwrap_or(0);
    let esr_el1 = compared
        .iter()
        .position(|register| register.qemu == "ESR_EL1")
        .unwrap_or(0);
    let mut run = Run {
        memory: memory_group,
        follower,
        counts: Counts {
            keep: samples,
            features: Some(lead.model().features),
            few_vectors: memory_group || lanes,
            sampled: if system && !translated {
                formats.clone()
            } else {
                Vec::new()
            },
            compared,
            translated: translated.then_some((IMAGE_BASE, if stage2 { esr_el1 } else { esr })),
            stage2_esr: stage2.then_some(esr),
            executed_corpus: executed_corpus.map(|path| (path, BTreeMap::new())),
            ..Counts::default()
        },
        rng: Rng(seed ^ 0x5eed),
    };
    let mut generator = Generator::new(seed);
    generator.lead = lead;
    generator.features = lead.model().features;
    generator.el2 = el2;
    generator.stage2 = stage2;
    println!("leader: {} as {}", lead.name(), run.follower.model.name);
    if lead.masked() {
        print_mask(lead);
    }
    if !probe.is_empty() {
        return probe_rounds(&mut run, &mut generator, &probe, probe_offset, memory_group);
    }
    if translated {
        let profile = if walk {
            translate::MAX_WALK
        } else if walk_16k {
            translate::V8_5_WALK
        } else {
            lead.profile()
        };
        return translated_rounds(
            &mut run,
            &mut generator,
            profile,
            per_class,
            // A corpus entry replays as QEMU's `cortex-a53`.
            corpus_out
                .as_deref()
                .filter(|_| !walk && lead == Lead::CortexA53),
            &Header {
                group: &group_name,
                seed,
                qemu: &qemu,
                started,
            },
        );
    }
    if memory_group {
        return memory_rounds(
            &mut run,
            &mut generator,
            &formats,
            per_class,
            &traces,
            corpus_out.as_deref(),
            &Header {
                group: &group_name,
                seed,
                qemu: &qemu,
                started,
            },
        );
    }

    // --- the random phase ---------------------------------------------------
    let mut unconstrained = 0;
    loop {
        let short: Vec<FormatClass> = formats
            .iter()
            .copied()
            .filter(|format| run.counts.of_format(*format) < per_class)
            .collect();
        if short.is_empty() {
            break;
        }
        if system {
            let words = if pauth {
                generator.pauth_image(IMAGE_BASE, SYSTEM_IMAGE_WORDS)
            } else {
                generator.system_image(IMAGE_BASE, SYSTEM_IMAGE_WORDS)
            };
            let mut first = start(&mut generator, IMAGE_BASE + TABLE_BYTES);
            if el2 {
                first.cpsr = first.cpsr & 0xf000_0000 | el2::CPSR_EL2H;
            }
            let round = Round {
                memory: vec![(IMAGE_BASE, bytes(&words))],
                start: first,
                // The FP group has the FP values (card C4). Here the vector
                // registers start at zero, and the stream writes FPCR.
                vectors: Some(Default::default()),
                budget: SYSTEM_BUDGET,
                visits: 4,
                reset: true,
                exempt: (IMAGE_BASE, IMAGE_BASE + TABLE_BYTES),
            };
            run.round(&round)?;
            if run.counts.rounds.is_multiple_of(200) {
                let least = formats
                    .iter()
                    .map(|format| run.counts.of_format(*format))
                    .min()
                    .unwrap_or(0);
                eprintln!(
                    "random phase: {} rounds, the class with the fewest has {least} of {per_class}, {:.0} s",
                    run.counts.rounds,
                    started.elapsed().as_secs_f64()
                );
            }
            continue;
        }
        // Three words in four are of a class that is still short of its
        // count. The others keep every class of the group in every image.
        let (words, loose) = generator.image(IMAGE_BASE, image_words, |rng| {
            if rng.chance(3, 4) {
                short[rng.below(short.len() as u64) as usize]
            } else {
                formats[rng.below(formats.len() as u64) as usize]
            }
        });
        unconstrained += loose;
        // A round without branches runs its image from the start.
        let pc = if vectors {
            IMAGE_BASE
        } else {
            IMAGE_BASE + 4 * generator.rng.below(image_words as u64)
        };
        let round = Round {
            memory: vec![(IMAGE_BASE, bytes(&words))],
            start: start(&mut generator, pc),
            vectors: vectors.then(|| start_vectors(&mut generator)),
            budget: image_words as u64 * if vectors { 1 } else { 2 },
            visits: 2,
            exempt: (0, 0),
            reset: false,
        };
        run.round(&round)?;
        if run.counts.rounds.is_multiple_of(5000) {
            let least = formats
                .iter()
                .map(|format| run.counts.of_format(*format))
                .min()
                .unwrap_or(0);
            eprintln!(
                "random phase: {} rounds, the class with the fewest has {least} of {per_class}, {:.0} s",
                run.counts.rounds,
                started.elapsed().as_secs_f64()
            );
        }
    }
    let random_rounds = run.counts.rounds;

    // --- the executed phase -------------------------------------------------
    let mut executed: Vec<u32> = Vec::new();
    for path in &traces {
        executed.extend(executed_encodings(&std::fs::read_to_string(path)?));
    }
    executed.sort_unstable();
    executed.dedup();
    let total_encodings = executed.len();
    // The encodings of the group that the leader's model decodes: a word of
    // a v8.x set is executed against a leader that has it (T7).
    let features = run.counts.features.unwrap_or(Features::SET_3D);
    later_sets(&executed, features);
    let listed = executed
        .iter()
        .filter(|word| generator.lead.listed_outside(**word).is_some())
        .count();
    executed.retain(|word| {
        generator.lead.listed_outside(*word).is_none()
            && vmlab_hv_tcg_aarch64::decode_for(*word, features)
                .is_some_and(|decoded| formats.contains(&decoded.record.info().format))
    });
    println!(
        "executed encodings of a record of tests/outside.txt that the leader has, left out (T3): {listed}"
    );
    run.counts.executed_phase = true;
    let is_branch = |word: &u32| {
        decode(*word).is_some_and(|decoded| BRANCH_FORMATS.contains(&decoded.record.info().format))
    };
    let (branches, straight): (Vec<u32>, Vec<u32>) = if system {
        (Vec::new(), Vec::new())
    } else {
        executed.iter().copied().partition(|word| is_branch(word))
    };
    let mut executed_verified = 0usize;
    // A system instruction runs alone, after a reset, with the vector table
    // of the streams and every register zero: an `MSR` then writes zero,
    // which turns nothing on. WFI is left out: it would stop QEMU.
    let mut waits = 0;
    // `MRS` and `MSR` of a register that the leader's CPU has and ours
    // leaves out by decision (the PMU, DESIGN.md V5) or that answers
    // otherwise on the leader (T5 of phase-aarch64-v8x).
    let mut left_out = 0;
    if system {
        let mut missed = Vec::new();
        // The rounds that the random streams cannot hold, at EL1.
        for (body, must) in directed().into_iter().filter(|_| !el2) {
            let mut words = vector_table(0x3c5);
            words.extend(asm::load(16, IMAGE_BASE));
            words.push(asm::msr(asm::reg::VBAR_EL1, 16));
            words.extend(&body);
            words.push(asm::b(0));
            let round = Round {
                memory: vec![(IMAGE_BASE, bytes(&words))],
                start: Core {
                    x: [0; 31],
                    sp: 0,
                    pc: IMAGE_BASE + TABLE_BYTES,
                    cpsr: CPSR_EL1H,
                },
                vectors: Some(Default::default()),
                budget: 200,
                visits: 2,
                reset: true,
                exempt: (IMAGE_BASE, IMAGE_BASE + TABLE_BYTES),
            };
            run.round(&round)?;
            for word in must {
                if !run.counts.distinct.values().any(|set| set.contains(&word)) {
                    return Err(format!("a directed round did not verify {word:08x}").into());
                }
            }
        }
        for word in &executed {
            if *word == 0xd503_207f {
                waits += 1;
                continue;
            }
            if word & 0xffc0_0000 == 0xd500_0000
                && word & (1 << 20) != 0
                && !lead.agreed((word >> 5) as u16)
            {
                left_out += 1;
                continue;
            }
            let mut words = vector_table(0x3c5);
            words.extend(asm::load(16, IMAGE_BASE));
            words.push(asm::msr(asm::reg::VBAR_EL1, 16));
            words.push(asm::movz(16, 0, 0));
            words.extend([*word, asm::NOP, asm::b(0)]);
            let round = Round {
                memory: vec![(IMAGE_BASE, bytes(&words))],
                start: Core {
                    x: [0; 31],
                    sp: 0,
                    pc: IMAGE_BASE + TABLE_BYTES,
                    cpsr: CPSR_EL1H,
                },
                vectors: Some(Default::default()),
                budget: 7,
                visits: 2,
                reset: true,
                exempt: (IMAGE_BASE, IMAGE_BASE + TABLE_BYTES),
            };
            run.round(&round)?;
            let verified = run.counts.distinct.values().any(|set| set.contains(word));
            if verified {
                executed_verified += 1;
            } else {
                missed.push(*word);
            }
        }
        if !missed.is_empty() {
            return Err(format!(
                "{} executed encodings were not verified, the first {:08x?}",
                missed.len(),
                &missed[..missed.len().min(8)]
            )
            .into());
        }
    }
    // Instructions that do not branch run many to a round. A zero word ends
    // the image, and both sides stop there.
    for chunk in straight.chunks(image_words - 1) {
        let mut words = chunk.to_vec();
        words.resize(image_words, 0);
        let round = Round {
            memory: vec![(IMAGE_BASE, bytes(&words))],
            start: start(&mut generator, IMAGE_BASE),
            vectors: vectors.then(|| start_vectors(&mut generator)),
            budget: chunk.len() as u64,
            visits: 1,
            exempt: (0, 0),
            reset: false,
        };
        let (_, verified) = run.round(&round)?;
        if verified != chunk.len() {
            return Err(format!(
                "a round of {} executed encodings verified {verified}",
                chunk.len()
            )
            .into());
        }
        executed_verified += verified;
    }
    // A branch runs alone: one instruction, then the registers are compared
    // at its target, or its target is compared when nothing is there.
    for (index, word) in branches.iter().enumerate() {
        let round = Round {
            memory: vec![(IMAGE_BASE, bytes(&[*word, 0]))],
            start: start(&mut generator, IMAGE_BASE),
            vectors: vectors.then(|| start_vectors(&mut generator)),
            budget: 1,
            visits: 1,
            exempt: (0, 0),
            reset: false,
        };
        let (_, verified) = run.round(&round)?;
        if verified != 1 {
            return Err(format!("the executed branch {word:08x} was not verified").into());
        }
        executed_verified += verified;
        if (index + 1).is_multiple_of(50_000) {
            eprintln!(
                "executed phase: {} of {} branches, {:.0} s",
                index + 1,
                branches.len(),
                started.elapsed().as_secs_f64()
            );
        }
    }

    let header = Header {
        group: &group_name,
        seed,
        qemu: &qemu,
        started,
    };
    header.print(random_rounds, unconstrained);
    print_formats(&run.counts, &formats);
    println!(
        "executed phase: {total_encodings} distinct encodings in {} traces, {} of the group ({} straight, {} branches), {executed_verified} verified",
        traces.len(),
        executed.len(),
        straight.len(),
        branches.len()
    );
    if !run.follower.exceptions.is_empty() {
        println!("exceptions that both sides took, with the same registers after them:");
        for (kind, count) in &run.follower.exceptions {
            println!("  {count:>9} {kind}");
        }
    }
    if system {
        println!(
            "{waits} WFI encodings left out, {left_out} encodings of registers that the model leaves out (the PMU) or that answer otherwise on the leader (T5), {} verified instructions that QEMU leads in (counter reads, host calls)",
            run.counts.led
        );
    }
    if run.follower.cpu.jit_enabled() {
        let jit = run.follower.cpu.jit_counts();
        println!(
            "JIT: {} blocks compiled, {} refused, {} instructions compiled, {} in the interpreter; \
             fast TLB: {} inlined accesses, {} misses, {} fills, {} flushes",
            jit.compiled,
            jit.refused,
            jit.compiled_instructions,
            jit.interpreted_instructions,
            jit.tlb_accesses,
            jit.tlb_misses,
            jit.tlb_fills,
            jit.tlb_flushes
        );
    }
    finish(
        &run.counts,
        &run.follower.outside,
        &formats,
        corpus_out.as_deref(),
        &header,
    )
}

/// The mask of T4 and the registers of T5 against a leader that is a later
/// CPU than the model.
fn print_mask(lead: Lead) {
    println!(
        "T4: PSTATE and SPSR_EL1 compared under {:#x}",
        lead.pstate_mask()
    );
    for (row, info) in sysreg::ROWS.iter().enumerate() {
        if let Some((mask, fixed)) = lead.write_mask(row) {
            println!(
                "T4: {} compared and written under {mask:#018x}, the other bits {fixed:#x}",
                info.name
            );
        }
    }
    let excluded = lead.excluded();
    let mut reasons: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (encoding, name) in excluded {
        reasons
            .entry(lead.why(*encoding).unwrap_or("no reason"))
            .or_default()
            .push(name);
    }
    println!(
        "T5: {} encodings answer otherwise on the leader and stay out of the streams",
        excluded.len()
    );
    for (why, names) in reasons {
        println!("T5: {} {why}: {}", names.len(), names.join(" "));
    }
}

struct Header<'a> {
    group: &'a str,
    seed: u64,
    qemu: &'a str,
    started: Instant,
}

impl Header<'_> {
    fn print(&self, random_rounds: u64, unconstrained: u64) {
        println!(
            "lockstep group={} seed={} qemu={}",
            self.group, self.seed, self.qemu
        );
        println!(
            "random phase: {random_rounds} rounds, {unconstrained} words made without the constraints"
        );
    }
}

fn print_formats(counts: &Counts, formats: &[FormatClass]) {
    for format in formats {
        println!(
            "  {:<28} {:>9} instructions verified",
            format.name(),
            counts.of_format(*format)
        );
        for record in records_for(*format, counts.features.unwrap_or(Features::SET_3D)) {
            println!(
                "    {:<26} {:>9}, {:>9} distinct encodings",
                record.name(),
                counts.verified.get(&record).copied().unwrap_or(0),
                counts.distinct.get(&record).map_or(0, |set| set.len())
            );
        }
    }
}

/// The end of the report, the check that every record was verified, and the
/// corpus file.
fn finish(
    counts: &Counts,
    outside: &BTreeMap<String, u64>,
    formats: &[FormatClass],
    corpus_out: Option<&str>,
    header: &Header<'_>,
) -> Result<(), Failure> {
    println!("rounds ended by:");
    for (end, count) in &counts.ends {
        println!("  {count:>9} {end}");
    }
    if !outside.is_empty() {
        println!("words undefined on our side only that the leader ran (T3), by record:");
        for (record, count) in outside {
            println!("  {count:>9} {record}");
        }
    }
    if !counts.later_state.is_empty() {
        println!("verified accesses of the state that only some models have:");
        for (name, count) in &counts.later_state {
            println!("  {count:>9} {name}");
        }
    }
    let total: u64 = counts.verified.values().sum();
    println!(
        "total: {total} instructions verified in {} rounds, no difference, {:.0} s",
        counts.rounds,
        header.started.elapsed().as_secs_f64()
    );
    let missing: Vec<&str> = formats
        .iter()
        .flat_map(|format| records_for(*format, counts.features.unwrap_or(Features::SET_3D)))
        .filter(|record| !counts.verified.contains_key(record))
        .filter(|record| !UNDEFINED_BY_DECISION.contains(&record.name()))
        .map(Record::name)
        .collect();
    if !missing.is_empty() {
        return Err(format!("records of the group that no round verified: {missing:?}").into());
    }
    if let Some(path) = corpus_out {
        let mut text = format!(
            "# Instructions of the lockstep group {} with the registers that QEMU had before\n\
             # and after them: {} of each record, sampled from a run with the seed {}.\n\
             # Made by `just tcg-a64-lockstep` (examples/a64_lockstep.rs --corpus-out).\n",
            header.group, counts.keep, header.seed
        );
        let mut refused = 0;
        for samples in counts.samples.values() {
            for entry in samples {
                // An entry must replay alone, which is how `just ci::check`
                // runs it.
                if let Err(error) = entry.replay() {
                    // An instruction with the MMU on that changes its own
                    // translation names memory that a replay cannot hold.
                    if counts.translated.is_none() {
                        eprintln!("not in the corpus: {error}");
                    }
                    refused += 1;
                    continue;
                }
                text.push_str(&entry.line());
                text.push('\n');
            }
        }
        if let Some(parent) = std::path::Path::new(path).parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, text)?;
        println!("wrote the corpus samples to {path}, {refused} did not replay alone");
        if refused != 0 && counts.translated.is_none() {
            return Err("verified instructions that do not replay alone".into());
        }
    }
    if let Some((path, entries)) = &counts.executed_corpus {
        let mut text = format!(
            "# The distinct encodings of the sets after Armv8.0 that a guest boot executed, of the\n\
             # lockstep group {}, each with the registers that the leader had before and after it\n\
             # (phase-aarch64-v8x T7). Made by `just tcg-a64-lockstep` (examples/a64_lockstep.rs\n\
             # --encodings <trace> --executed-corpus).\n",
            header.group
        );
        let mut refused = Vec::new();
        for (encoding, entry) in entries {
            if let Err(error) = entry.replay() {
                refused.push(format!("{encoding:08x}: {error}"));
                continue;
            }
            text.push_str(&entry.line());
            text.push('\n');
        }
        if let Some(parent) = std::path::Path::new(path).parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, text)?;
        println!(
            "wrote {} executed encodings of the later sets to {path}, {} did not replay alone",
            entries.len() - refused.len(),
            refused.len()
        );
        if !refused.is_empty() {
            return Err(format!("executed encodings that do not replay alone: {refused:?}").into());
        }
    }
    Ok(())
}

/// The rounds of a group with the MMU on (card C8): streams over random
/// translation tables, until `per_class` cache, TLB and address translation
/// operations are verified.
fn translated_rounds(
    run: &mut Run,
    generator: &mut Generator,
    profile: Profile,
    per_class: u64,
    corpus_out: Option<&str>,
    header: &Header<'_>,
) -> Result<(), Failure> {
    let layout = Layout { base: IMAGE_BASE };
    let mut granules: BTreeMap<u32, u64> = BTreeMap::new();
    while run.counts.of_format(FormatClass::SystemXtI) < per_class {
        let image = generator.translated_image(layout, profile, TRANSLATED_ITEMS);
        for granule in image.granules {
            *granules.entry(granule).or_default() += 1;
        }
        let (x, sp, nzcv) = generator.registers((image.start, 0x1000));
        let round = Round {
            memory: image.memory,
            start: Core {
                x,
                sp,
                pc: image.start,
                cpsr: if generator.el2 {
                    el2::CPSR_EL2H
                } else {
                    CPSR_EL1H
                } | u32::from(nzcv) << 28,
            },
            vectors: Some(Default::default()),
            budget: TRANSLATED_BUDGET,
            visits: 4,
            reset: true,
            exempt: (
                layout.base,
                layout.base + translate::VECTORS_BYTES * if generator.stage2 { 2 } else { 1 },
            ),
        };
        run.round(&round)?;
        if run.counts.rounds.is_multiple_of(100) {
            eprintln!(
                "{} rounds, {} of {per_class} system operations, {:.0} s",
                run.counts.rounds,
                run.counts.of_format(FormatClass::SystemXtI),
                header.started.elapsed().as_secs_f64()
            );
        }
    }
    header.print(run.counts.rounds, 0);
    for (granule, halves) in &granules {
        println!(
            "  {halves:>9} halves of an address space with the {}K granule",
            (1u32 << granule) / 1024
        );
    }
    print_formats(
        &run.counts,
        &[FormatClass::SystemXtI, FormatClass::SystemLXtI],
    );
    let loads_and_stores: u64 = LOAD_STORE_FORMATS
        .iter()
        .map(|format| run.counts.of_format(*format))
        .sum();
    let total: u64 = run.counts.verified.values().sum();
    println!(
        "{loads_and_stores} loads and stores verified, and {} other instructions",
        total - loads_and_stores - run.counts.of_format(FormatClass::SystemXtI)
    );
    println!(
        "memory: {} verified instructions wrote {} bytes, every byte compared",
        run.counts.stores, run.counts.stored_bytes
    );
    println!(
        "stores of several parts that faulted after a different count of parts on the two sides: {}",
        run.follower.partial_stores
    );
    if run.follower.crossed_stage2_device > 0 {
        println!(
            "rounds that ended at an alignment fault of an access that leaves its 4K page from Device memory of stage 2 alone, not followed: {}",
            run.follower.crossed_stage2_device
        );
    }
    println!(
        "loads of several vector registers that faulted with other values in those registers on the two sides: {}",
        run.follower.partial_loads
    );
    println!("exceptions that both sides took, with the same registers after them:");
    for (kind, count) in &run.follower.exceptions {
        println!("  {count:>9} {kind}");
    }
    println!(
        "the syndromes of the verified instructions that took an exception (class and low byte):"
    );
    for (syndrome, count) in &run.counts.syndromes {
        println!("  {count:>9} {syndrome:#010x}");
    }
    finish(&run.counts, &run.follower.outside, &[], corpus_out, header)
}

/// Move the base register of `word`, or the stack pointer when that is its
/// base, by `offset` bytes.
fn move_base(x: &mut [u64; 31], sp: &mut u64, word: u32, offset: u64) {
    match decode(word).and_then(|decoded| vmlab_hv_tcg_aarch64::field(decoded.record, "rn", word)) {
        Some(31) => *sp = sp.wrapping_add(offset),
        Some(n) => x[n as usize] = x[n as usize].wrapping_add(offset),
        None => {}
    }
}

/// Run each sequence of words alone and print how its round ended.
fn probe_rounds(
    run: &mut Run,
    generator: &mut Generator,
    sequences: &[Vec<u32>],
    offset: u64,
    memory_group: bool,
) -> Result<(), Failure> {
    if memory_group {
        let data = generator.memory_bytes(WINDOW, WINDOW.1 as usize);
        run.follower.load_memory(WINDOW.0, &data)?;
    }
    for sequence in sequences {
        let first = sequence[0];
        let (mut x, mut sp, nzcv) = generator.registers_for(first, WINDOW);
        move_base(&mut x, &mut sp, first, offset);
        let mut words = sequence.clone();
        words.push(0);
        let round = Round {
            memory: vec![(IMAGE_BASE, bytes(&words))],
            start: Core {
                x,
                sp,
                pc: IMAGE_BASE,
                cpsr: CPSR_EL1H | u32::from(nzcv) << 28,
            },
            vectors: None,
            budget: words.len() as u64,
            visits: 1,
            exempt: (0, 0),
            reset: false,
        };
        let names: Vec<String> = sequence
            .iter()
            .map(|word| {
                format!(
                    "{word:08x} {}",
                    decode(*word).map_or("(undefined)", |decoded| decoded.record.name())
                )
            })
            .collect();
        let name = names.join(" + ");
        match run.follower.run(&round)? {
            Outcome::Agreed { end, verified } => {
                println!("{name}: {end:?}, {} verified", verified.len());
                for item in verified {
                    println!("  after {}", item.after);
                    for access in item.accesses {
                        println!("  {access:?}");
                    }
                }
            }
            Outcome::Differed { difference, .. } => print!("{name}: {difference}"),
        }
    }
    Ok(())
}

/// The lockstep of the loads and stores.
fn memory_rounds(
    run: &mut Run,
    generator: &mut Generator,
    formats: &[FormatClass],
    per_class: u64,
    traces: &[String],
    corpus_out: Option<&str>,
    header: &Header<'_>,
) -> Result<(), Failure> {
    // The data on both sides, and vector registers that are not all zero.
    let data = generator.memory_bytes(WINDOW, WINDOW.1 as usize);
    run.follower.load_memory(WINDOW.0, &data)?;
    let mut vectors = Vectors::default();
    for value in &mut vectors.v {
        *value = u128::from(generator.rng.next_u64()) << 64 | u128::from(generator.rng.next_u64());
    }
    run.follower.set_vectors(&vectors)?;
    let core = |(x, sp, nzcv): ([u64; 31], u64, u8)| Core {
        x,
        sp,
        pc: IMAGE_BASE,
        cpsr: CPSR_EL1H | u32::from(nzcv) << 28,
    };

    // --- the random phase ---------------------------------------------------
    let mut unconstrained = 0;
    loop {
        let short: Vec<FormatClass> = formats
            .iter()
            .copied()
            .filter(|format| run.counts.of_format(*format) < per_class)
            .collect();
        if short.is_empty() {
            break;
        }
        let (mut words, loose) = generator.image(IMAGE_BASE, MEMORY_IMAGE_WORDS, |rng| {
            if rng.chance(3, 4) {
                short[rng.below(short.len() as u64) as usize]
            } else {
                formats[rng.below(formats.len() as u64) as usize]
            }
        });
        unconstrained += loose;
        // The zero word ends the round on both sides.
        words.push(0);
        let registers = generator.memory_registers(WINDOW);
        let round = Round {
            memory: vec![(IMAGE_BASE, bytes(&words))],
            start: core(registers),
            vectors: None,
            budget: words.len() as u64,
            visits: 1,
            exempt: (0, 0),
            reset: false,
        };
        run.round(&round)?;
        if run.counts.rounds.is_multiple_of(20_000) {
            let least = formats
                .iter()
                .map(|format| run.counts.of_format(*format))
                .min()
                .unwrap_or(0);
            eprintln!(
                "random phase: {} rounds, the class with the fewest has {least} of {per_class}, {:.0} s",
                run.counts.rounds,
                header.started.elapsed().as_secs_f64()
            );
        }
    }
    let random_rounds = run.counts.rounds;

    // --- the executed phase -------------------------------------------------
    let mut executed: Vec<u32> = Vec::new();
    for path in traces {
        executed.extend(executed_encodings(&std::fs::read_to_string(path)?));
    }
    executed.sort_unstable();
    executed.dedup();
    let total_encodings = executed.len();
    // The encodings of the group that the leader's model decodes: a word of
    // a v8.x set is executed against a leader that has it (T7).
    let features = run.counts.features.unwrap_or(Features::SET_3D);
    later_sets(&executed, features);
    let listed = executed
        .iter()
        .filter(|word| generator.lead.listed_outside(**word).is_some())
        .count();
    executed.retain(|word| {
        generator.lead.listed_outside(*word).is_none()
            && vmlab_hv_tcg_aarch64::decode_for(*word, features)
                .is_some_and(|decoded| formats.contains(&decoded.record.info().format))
    });
    println!(
        "executed encodings of a record of tests/outside.txt that the leader has, left out (T3): {listed}"
    );
    run.counts.executed_phase = true;
    // Each encoding runs alone, with a base register that points into the
    // data, so that it runs to its end. Where its address is not aligned
    // that way, it runs again at another place of the image (a literal) and
    // then with the base moved by 1 to 15 bytes: the guest that executed it
    // had an aligned address.
    let mut places: Vec<(u64, u64)> = vec![(0, 0), (4, 0), (8, 0), (12, 0)];
    places.extend((1..16).map(|offset| (0, offset)));
    let (mut executed_verified, mut executed_faulted) = (0usize, 0usize);
    let mut faulted: Vec<u32> = Vec::new();
    for (index, word) in executed.iter().enumerate() {
        let mut verified = false;
        for (pc_offset, base_offset) in &places {
            let (mut x, mut sp, nzcv) = generator.registers_for(*word, WINDOW);
            move_base(&mut x, &mut sp, *word, *base_offset);
            let pc = IMAGE_BASE + pc_offset;
            let round = Round {
                memory: vec![(pc, bytes(&[*word, 0]))],
                start: Core {
                    pc,
                    ..core((x, sp, nzcv))
                },
                vectors: None,
                budget: 2,
                visits: 1,
                exempt: (0, 0),
                reset: false,
            };
            if run.round(&round)?.1 == 1 {
                verified = true;
                break;
            }
        }
        if verified {
            executed_verified += 1;
        } else {
            executed_faulted += 1;
            faulted.push(*word);
        }
        if (index + 1).is_multiple_of(50_000) {
            eprintln!(
                "executed phase: {} of {} encodings, {:.0} s",
                index + 1,
                executed.len(),
                header.started.elapsed().as_secs_f64()
            );
        }
    }

    // --- the report -----------------------------------------------------------
    header.print(random_rounds, unconstrained);
    print_formats(&run.counts, formats);
    println!(
        "executed phase: {total_encodings} distinct encodings in {} traces, {} of the group, {executed_verified} verified, {executed_faulted} ended in the same exception on both sides at every place that was tried",
        traces.len(),
        executed.len()
    );
    for word in faulted.iter().take(20) {
        println!(
            "  not run to its end: {word:08x} {}",
            vmlab_hv_tcg_aarch64::decode_for(*word, features)
                .map_or("(undefined)", |decoded| decoded.record.name())
        );
    }
    println!(
        "memory: {} verified instructions wrote {} bytes, every byte compared",
        run.counts.stores, run.counts.stored_bytes
    );
    if formats.contains(&FormatClass::BaseCAS) {
        println!(
            "compare and swap: {} wrote, {} found another value",
            run.counts.compare_wrote, run.counts.compare_failed
        );
    }
    println!(
        "exclusive stores: {} wrote, {} did not",
        run.counts.exclusive_wrote, run.counts.exclusive_failed
    );
    println!(
        "stores of several parts that failed after a different count of parts on the two sides: {}",
        run.follower.partial_stores
    );
    finish(
        &run.counts,
        &run.follower.outside,
        formats,
        corpus_out,
        header,
    )
}
