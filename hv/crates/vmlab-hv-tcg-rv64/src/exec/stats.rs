//! The counts of a run of the riscv64 core that the JIT line of the vCPU
//! prints (phase 3c, DESIGN.md C1): the counters of `measure/probe.patch`
//! as product code. They are kept with the JIT on and off, and cost a
//! counter add on the paths they count, two clock reads for each
//! translation and compile, and one map entry for each physical block
//! (the alias count).
//!
//! Sources read: none beyond the design.

use std::hash::BuildHasherDefault;

use super::KeyHasher;
use vmlab_hv_tcg_ir::native::fasthash::SplitMap;

/// The kinds of a stop: an instruction that ends its block and runs in
/// the loop (DESIGN.md S2c), by the names of the JIT line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopKind {
    Amo,
    Lr,
    Sc,
    Fence,
    Csr,
    SfenceVma,
    /// `mret` and `sret`.
    Return,
    Wfi,
    Ecall,
    Ebreak,
    Illegal,
    /// A load or a store that the translation, PMP or the memory refused.
    Fault,
}

/// The names of the stop kinds, in the order of `StopKind`.
pub const STOP_KIND_NAMES: [&str; STOP_KINDS] = [
    "amo",
    "lr",
    "sc",
    "fence",
    "csr",
    "sfence.vma",
    "mret/sret",
    "wfi",
    "ecall",
    "ebreak",
    "illegal",
    "fault",
];

/// The number of stop kinds.
pub const STOP_KINDS: usize = 12;

/// The buckets of the histogram of runs per block: a block that the loop
/// ran `n` times is in bucket `min(floor(log2 n), RUN_BUCKETS - 1)`, so
/// bucket 0 is one run, bucket 1 two or three, and the last 2^15 or more.
pub const RUN_BUCKETS: usize = 16;

/// The SBI extension of the timer, `TIME` (SBI 0.2 and later), in `a7`.
const SBI_TIME: u64 = 0x5449_4d45;

/// The counts of one hart since the CPU was made.
#[derive(Clone, Debug, Default)]
pub struct Stats {
    /// Translations of a `(physical PC, context)` that the hart had
    /// translated before at another virtual PC (DESIGN.md W2), and those
    /// of them in U-mode.
    pub aliases: u64,
    pub aliases_user: u64,
    /// The time of the translations, in nanoseconds.
    pub translate_ns: u64,
    /// Compiles of a block (`jit::compile`, the shape and the emitter),
    /// those the emitter refused among them, and their time.
    pub compiles: u64,
    pub compile_ns: u64,
    /// Blocks that the interpreter ran, and their instructions; a block of
    /// no instruction is a stop at its head (DESIGN.md K2).
    pub interpreted_blocks: u64,
    pub interpreted_instructions: u64,
    /// Stops by kind (`StopKind`): at the head of a block, which then has
    /// no instruction of its own, and at the end of a block after its
    /// instructions.
    pub stops_head: [u64; STOP_KINDS],
    pub stops_end: [u64; STOP_KINDS],
    /// CSR accesses by number that write the CSR, and that only read it.
    pub csr_writes: Box<CsrCounts>,
    pub csr_reads: Box<CsrCounts>,
    /// `sfence.vma` by its operands: neither, an ASID, an address, both.
    pub sfence_all: u64,
    pub sfence_asid: u64,
    pub sfence_page: u64,
    pub sfence_page_asid: u64,
    /// `ecall`s from S-mode to the SBI timer: `sbi_set_timer` of the
    /// `TIME` extension, and the legacy call (extension 0). Without Sstc
    /// every timer that a kernel sets is one of them (DESIGN.md K7, Q3).
    pub sbi_timer: u64,
    /// The histogram of runs per block (`RUN_BUCKETS`) of the blocks that
    /// left the store. `Cpu::run_histogram` adds the blocks in it.
    pub dropped_runs: [u64; RUN_BUCKETS],
    /// The virtual PC of the first translation of each `(physical PC,
    /// context)`.
    seen: SplitMap<(u64, u32), u64, BuildHasherDefault<KeyHasher>>,
}

/// A count for each CSR number.
#[derive(Clone, Debug)]
pub struct CsrCounts(pub [u64; 4096]);

impl Default for CsrCounts {
    fn default() -> Self {
        Self([0; 4096])
    }
}

impl CsrCounts {
    /// The `n` CSRs counted most, most first, as `(number, count)`; none
    /// of no count.
    pub fn top(&self, n: usize) -> Vec<(u16, u64)> {
        let mut counted: Vec<(u16, u64)> = self
            .0
            .iter()
            .enumerate()
            .filter(|(_, count)| **count > 0)
            .map(|(number, count)| (number as u16, *count))
            .collect();
        counted.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        counted.truncate(n);
        counted
    }
}

impl Stats {
    /// A translation of the block at the virtual PC `pc` from `physical`
    /// in `context` (`jit::context_key`), whose bits 1 and 2 are the mode.
    pub(super) fn translated(&mut self, pc: u64, physical: u64, context: u32) {
        match self.seen.insert((physical, context), pc) {
            Some(other) if other != pc => {
                self.aliases += 1;
                if (context >> 1) & 3 == 0 {
                    self.aliases_user += 1;
                }
            }
            _ => {}
        }
    }

    /// The store was emptied: no translation is an alias of one before.
    pub(super) fn forget(&mut self) {
        self.seen = SplitMap::default();
    }

    /// A stop of `kind` ran, at the head of its block when `head`.
    pub(super) fn stop(&mut self, kind: StopKind, head: bool) {
        let counts = if head {
            &mut self.stops_head
        } else {
            &mut self.stops_end
        };
        counts[kind as usize] += 1;
    }

    /// A CSR access of `number` that writes the CSR when `writes`.
    pub(super) fn csr(&mut self, number: u16, writes: bool) {
        let counts = if writes {
            &mut self.csr_writes
        } else {
            &mut self.csr_reads
        };
        counts.0[usize::from(number) & 0xfff] += 1;
    }

    /// An `sfence.vma` with an address when `page` and an ASID when `asid`.
    pub(super) fn sfence(&mut self, page: bool, asid: bool) {
        match (page, asid) {
            (false, false) => self.sfence_all += 1,
            (false, true) => self.sfence_asid += 1,
            (true, false) => self.sfence_page += 1,
            (true, true) => self.sfence_page_asid += 1,
        }
    }

    /// An `ecall` from S-mode with `a7` and `a6`.
    pub(super) fn supervisor_ecall(&mut self, a7: u64, a6: u64) {
        if (a7 == SBI_TIME && a6 == 0) || a7 == 0 {
            self.sbi_timer += 1;
        }
    }

    /// A block that the loop ran `runs` times left the store.
    pub(super) fn dropped(&mut self, runs: u32) {
        if runs > 0 {
            self.dropped_runs[run_bucket(runs)] += 1;
        }
    }
}

/// The bucket of the histogram of runs per block for `runs` runs, at
/// least one.
pub fn run_bucket(runs: u32) -> usize {
    (runs.max(1).ilog2() as usize).min(RUN_BUCKETS - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_count_falls_in_its_power_of_two_bucket() {
        assert_eq!(run_bucket(1), 0);
        assert_eq!(run_bucket(2), 1);
        assert_eq!(run_bucket(3), 1);
        assert_eq!(run_bucket(4), 2);
        assert_eq!(run_bucket(1 << 15), RUN_BUCKETS - 1);
        assert_eq!(run_bucket(u32::MAX), RUN_BUCKETS - 1);
    }

    #[test]
    fn an_alias_is_a_second_virtual_pc_of_one_physical_block() {
        let mut stats = Stats::default();
        // U-mode: bits 1 and 2 of the context are 0.
        stats.translated(0x1000, 0x8000_1000, 1);
        stats.translated(0x1000, 0x8000_1000, 1);
        assert_eq!(stats.aliases, 0, "a translation again at the same PC");
        stats.translated(0x2000, 0x8000_1000, 1);
        // S-mode, another context: not an alias of the U-mode block.
        stats.translated(0x3000, 0x8000_1000, 1 | 1 << 1);
        stats.translated(0x4000, 0x8000_1000, 1 | 1 << 1);
        assert_eq!((stats.aliases, stats.aliases_user), (2, 1));
        stats.forget();
        stats.translated(0x5000, 0x8000_1000, 1);
        assert_eq!(stats.aliases, 2, "the store was emptied");
    }

    #[test]
    fn the_sbi_timer_calls_are_the_time_extension_and_the_legacy_call() {
        let mut stats = Stats::default();
        stats.supervisor_ecall(SBI_TIME, 0);
        stats.supervisor_ecall(0, 7);
        stats.supervisor_ecall(SBI_TIME, 1);
        stats.supervisor_ecall(0x10, 0);
        assert_eq!(stats.sbi_timer, 2);
    }

    #[test]
    fn the_top_csrs_are_the_most_counted_first() {
        let mut stats = Stats::default();
        for _ in 0..3 {
            stats.csr(0x100, false);
        }
        stats.csr(0x141, false);
        stats.csr(0x180, true);
        assert_eq!(stats.csr_reads.top(1), vec![(0x100, 3)]);
        assert_eq!(stats.csr_reads.top(5), vec![(0x100, 3), (0x141, 1)]);
        assert_eq!(stats.csr_writes.top(5), vec![(0x180, 1)]);
    }
}
