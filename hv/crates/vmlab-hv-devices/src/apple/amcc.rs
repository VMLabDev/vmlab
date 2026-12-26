//! The lock block of the M1's memory controller (phase macos-m1, card
//! #2684, MS1 Q1 O1): the registers that `/chosen/lock-regs/amcc` and its
//! child `amcc-ctrr-a` describe, through which the kernel of macOS keeps
//! its read-only region (CTRR) in the memory controller and locks it.
//!
//! **Sources.** The layout, [`M1`], is the reading of a real M1
//! (MacBookPro17,1, board J293, macOS 26.6 25G72), read with `ioreg` from
//! the `/chosen/lock-regs` subtree that iBoot leaves, on 2026-12-17:
//! register offsets, masks, values and limits, no identity value. The 13.5
//! restore image's tree has the same nodes, empty. The behaviour is the
//! smallest that the trace of the 13.5 kernel needs (T8, the runs of card
//! #2684 in `MS1-REPORT.md`), and every part of it is marked TR (MN5,
//! HM4): no public text describes these registers. The published XNU
//! (T3) names the properties only through the panic of MS1; its
//! `amcc_rorgn_*.c` files are not in the tag. Nothing is copied.
//!
//! **What the model does.** The block is the aperture of [`M1`]:
//! `plane-count` planes `plane-stride` apart, and a broadcast register past
//! them. The trace of the 13.5 kernel up to its next stop (MS1b) reads the
//! lower and the upper limit of each of the four planes, once each, before
//! any write, and touches nothing else of the block: those reads are TR
//! (they return the reset value 0, as no iBoot ran). The other parts follow
//! the description that the reading gives, are TR by the same reading, and
//! wait for a trace that uses them.
//!
//! - In each plane, the four CTRR registers of `amcc-ctrr-a` (the lower
//!   and upper limits, the enable and the lock) keep what is written (TR).
//!   They read 0 at reset.
//! - Once a plane's lock register holds the lock value under its mask, the
//!   four CTRR registers of that plane keep their values and drop a write
//!   (TR): the lock is one-way until a reset.
//! - Each plane's register of `cache-status-reg-offset` reads the value of
//!   `cache-status-reg-value` under its mask at reset, the state the
//!   kernel waits for before it locks, and keeps what is written under
//!   that mask (TR; the cache enable below).
//! - The broadcast register keeps what is written (TR). While it holds
//!   its value under its mask, a write of a register of plane 0 is a
//!   write of the same register of every plane (TR, card #2739: the 13.5
//!   kext of the memory cache sets the bit, writes one register of plane
//!   0, clears the bit, and then reads the result in the other planes).
//!   A write of another plane goes to that plane only.
//! - Any other offset reads 0, drops a write, and its first access is
//!   logged: no register is made up beyond what the readings name (the
//!   words of card #2730 are below).
//! - An access is to the 32-bit register that holds its first byte; the
//!   registers are 32 bits wide (the masks of the reading), and an access
//!   of 8 bytes is two registers, low first.
//! - Snapshot and reset: the stored registers, in one section.
//!
//! **The enable of the memory cache** (card #2739, MC6q). The 13.5 kext of
//! the memory cache writes the register of `cache-status-reg-offset` of
//! plane 0 (+0x1c00) once and then reads the word after it (+0x1c04)
//! without end: with no register there it read 0, the kext's start never
//! came back, and nothing that waits for that kext went on (the power
//! manager's driver, and with it the start of the other CPUs and every
//! interrupt of a device).
//!
//! - *Source:* m1n1 v1.9.9 (T2), `src/mcc.c`, `mcc_enable_cache`: for the
//!   T8103, `PLANE_CACHE_ENABLE` is +0x1c00 of each plane and takes the
//!   count of ways to enable (16), `PLANE_CACHE_STATUS` is +0x1c04, its
//!   bits 14 to 10 are the count of data ways and its bits 9 to 5 the count
//!   of tag ways that are on, and the cache is on once both hold the count
//!   that was written. T2 waits at most 10 ms for it.
//! - *What the model does:* the enable register keeps the ways written
//!   under the mask of the tree's property, and [`CacheCounts`] reads that
//!   count in both fields at once: the model has no cache and nothing to
//!   wait for. A write of the counts is dropped. The kext writes the
//!   enable of plane 0 under the broadcast and then reads the counts of
//!   each plane.
//! - *Mark: TR.* The fields are T2's, and the kext's own use of them is
//!   one trace. That a real M1 reaches the counts, and how fast, is T2's
//!   loop and no measurement of ours.
//!
//! **The two DRAM configuration registers of the DCS blocks** (card #2736,
//! MC6n). The memory controller has a third range, the DCS blocks, which is
//! outside the aperture of the lock block: `reg` 2 of `/arm-io/mcc`. The
//! 13.5 kext of the memory cache reads two registers of each of its 8
//! blocks, 16 reads of 4 bytes, and writes none (the trace of MC6k, F6).
//! [`M1_DCS`] and [`DramCfg`] answer those 16 reads and nothing else.
//!
//! - *Source of the names, the offsets, the stride and the values:* m1n1
//!   v1.9.9 (T2), `src/mcc.c`: for the T8103 the DCS blocks are 0x40000
//!   apart from `reg` 2 of `/arm-io/mcc` on, `DRAMCFG0` is at +0xdc4 and
//!   `DRAMCFG1` at +0xdbc, and each has a default value and a fast value.
//!   The model answers the default values. Facts only, nothing copied.
//! - *Source of the base and the count:* the trace of MC6k places the 16
//!   reads in 8 blocks from `0x2_0020_0000` on. T2 takes the count from the
//!   tree's `dcs_num_channels` and gives no number.
//! - *Mark: TR.* T2 defines the values and no code of the tag reads or
//!   writes the registers, so no text says that a real M1 holds the default
//!   after iBoot, in each of the 8 blocks, or that the registers are
//!   read-only. The model answers the same pair in every block. The
//!   reading of the J293 Mac of card #2730 (m1n1's screen page, below)
//!   gives these two values in all 8 blocks.
//! - *A write is dropped,* as it was when no device decoded the address,
//!   and the first one is logged: no trace has a write, and the fast values
//!   say that the real registers can be written.
//! - *Only these two words of a block are decoded.* Every other address of
//!   the DCS blocks stays with no device: it reads 0, drops a write and is
//!   logged by the machine with the tree's node (HM2). So each register is
//!   a device of 4 bytes on the bus. An access that starts in the word and
//!   runs past it reads 0 in the bytes past it.
//! - No state: nothing to snapshot or to reset.
//!
//! **The words of each plane from +0xa000 to +0xa0fc** (card #2730, MC6l).
//! The 13.5 kext of the memory cache asserts that the word at +0xa010 of
//! plane 0 is not 0 (its `pDSIDLimits_T8103[dsidGroup]`, MC6k: matched by
//! address, 4 bytes). [`M1_PLANE_WORDS`] holds the 64 words of that range,
//! and every plane of [`M1`] reads them.
//!
//! - *Source:* the reading of a real M1 (MacBookPro17,1, board J293) on
//!   2026-12-18: m1n1 v1.9.9 with the screen page of card #2737
//!   (`VMLAB_SCREEN=1`, MC6o) read the range of all four planes right
//!   after iBoot and printed it on the Mac's screen, the operator took a
//!   photo of the page, and the overseer transcribed it. So the words are
//!   as iBoot leaves them for the stub (boot firmware 13.5 under the 26.6
//!   system firmware, MR2 of `M1N1-SETUP.md`), before any kext runs. All
//!   four planes read the same. Register values only, no identity value.
//! - *Mark: TR.* No public text names these registers or gives a value.
//!   The kext's name says that they are limits of DSID groups, with the
//!   group's word at 0xa000 + 4 x group (one sample, MC6k). The values
//!   passed through a photo and a transcription by hand.
//! - *Only the offsets of the read range are filled.* The reading's last
//!   32 words (+0xa080 to +0xa0fc) are 0, and the model answers them as
//!   read words, not as unknown ones. Past +0xa0fc nothing is added.
//! - *A word keeps what is written* (TR), in its plane only, and a reset
//!   puts the reading back. The 13.5 kext, once past the assertion, reads
//!   14 of the words of plane 0 and writes the same 14, 4 with a value that
//!   is not the one read (the runs of MC6l), so a model that drops the
//!   write would answer a later read with a value the kext replaced. No
//!   trace shows a read after such a write, and no text says what a real
//!   M1 answers. The words are part of the snapshot. A snapshot from
//!   before this card has none and restores the reading.
//! - The CTRR limits are not part of the range and stay 0 at reset (Q5),
//!   but for a kernel under the page table monitor (below).
//!
//! **The limits of a boot under the page table monitor** (card #3258,
//! G1453). The monitor of 27.3.1 reads the lower and the upper limit of
//! each plane, before it writes any, and gives the CPU's own CTRR range
//! those bounds: with limits of 0 that range is the first page of RAM and
//! holds none of the monitor. So the boot stage sets them, as iBoot does on a real
//! Mac, through [`Layout::with_region`]. m1n1 (T2, `hv/amcc.py`,
//! `VirtualAMCC`) gives the rule: a limit counts pages of `page-size-shift`
//! from the start of RAM, and the upper one names the last page of the
//! range. The enable and the lock stay 0 for the guest to write.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{BusDevice, DeviceError, Resettable, Snapshot};

/// Words of each plane with a value at reset (card #2730): the offset of
/// the first one in a plane, and the 32-bit words from there on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlaneWords {
    pub offset: u64,
    pub words: &'static [u32],
}

impl PlaneWords {
    /// The index of the word at the aligned offset `at` of a plane, if it
    /// is one of these.
    fn index(&self, at: u64) -> Option<usize> {
        let index = usize::try_from(at.checked_sub(self.offset)? / 4).ok()?;
        (index < self.words.len()).then_some(index)
    }
}

/// The words of each plane of the M1's memory controller from +0xa000 to
/// +0xa0fc, as iBoot leaves them: the reading of a real M1 (J293) with
/// m1n1 v1.9.9 and the screen page of card #2737, from the operator's
/// photo, 2026-12-18. The same in all four planes. The word at +0xa010 is
/// the one that the 13.5 kext asserts on (MC6k). They are the values at
/// reset. TR: see the module's text.
pub const M1_PLANE_WORDS: PlaneWords = PlaneWords {
    offset: 0xa000,
    words: &[
        // +0xa000
        0x0001_0040,
        0x002b_0020,
        0x0001_0040,
        0x0001_0020,
        0x0002_0040,
        0x0001_0040,
        0x0001_0020,
        0x0001_0010,
        // +0xa020
        0x0003_0008,
        0x0040_0040,
        0x0003_0040,
        0x0001_0040,
        0x0001_0020,
        0x0001_0040,
        0x0001_0020,
        0x0001_0040,
        // +0xa040
        0x0001_0040,
        0x0040_0040,
        0x0040_0040,
        0x0040_0040,
        0x0040_0040,
        0x0040_0040,
        0x0040_0040,
        0x0040_0040,
        // +0xa060
        0x0040_0040,
        0x0040_0040,
        0x0040_0040,
        0x0040_0040,
        0x0040_0040,
        0x0040_0040,
        0x0040_0040,
        0x0040_0040,
        // +0xa080 to +0xa0fc: read as 0.
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
    ],
};

/// A register as the tree describes it: its offset in a plane (or in the
/// aperture, for the broadcast register), its mask, and the value the
/// kernel writes or waits for under that mask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Field {
    pub offset: u64,
    pub mask: u32,
    pub value: u32,
}

/// The word that says how many ways of a plane's memory cache are on
/// (card #2739): its offset in a plane and the low bit of its two count
/// fields. No property of the tree describes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CacheCounts {
    pub offset: u64,
    /// The count of data ways that are on.
    pub data_shift: u32,
    /// The count of tag ways that are on.
    pub tag_shift: u32,
}

/// The lock block as `/chosen/lock-regs/amcc` and `amcc-ctrr-a` describe
/// it: the properties of the two nodes, by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    /// `aperture-count`, `aperture-phys-addr` and `aperture-size`.
    pub aperture_count: u32,
    pub aperture_phys_addr: u64,
    pub aperture_size: u32,
    /// `plane-count` and `plane-stride`.
    pub plane_count: u32,
    pub plane_stride: u32,
    /// `broadcast-reg-offset`, `-mask` and `-value`: an offset in the
    /// aperture.
    pub broadcast: Field,
    /// `cache-status-reg-offset`, `-mask` and `-value`: an offset in each
    /// plane. The register is the cache's enable: the count of ways.
    pub cache_status: Field,
    /// The counts of the ways that are on, which follow the enable.
    pub cache_counts: CacheCounts,
    /// `amcc-ctrr-a`: `lower-limit-reg-offset` and `-mask`. The value, which
    /// the tree does not name, is that at reset: 0, or the boot stage's
    /// ([`Layout::with_region`]).
    pub lower_limit: Field,
    /// `upper-limit-reg-offset` and `-mask`, with a value as above.
    pub upper_limit: Field,
    /// `enable-reg-offset`, `-mask` and `-value`.
    pub enable: Field,
    /// `lock-reg-offset`, `-mask` and `-value`.
    pub lock: Field,
    /// `page-size-shift`: the limits count pages of this size.
    pub page_size_shift: u32,
    /// Words of each plane that hold these values at reset and keep what
    /// is written (card #2730). No property of the tree describes them.
    pub plane_words: PlaneWords,
}

impl Layout {
    /// The layout whose limits hold, at each reset, the bytes from `start`
    /// up to `end` of a RAM that starts at `ram`.
    pub fn with_region(mut self, ram: u64, start: u64, end: u64) -> Self {
        let page = |address: u64| ((address - ram) >> self.page_size_shift) as u32;
        self.lower_limit.value = page(start);
        self.upper_limit.value = page(end - 1);
        self
    }
}

/// The reading of a real M1 (J293, macOS 26.6 25G72, `ioreg`, 2026-12-17).
pub const M1: Layout = Layout {
    aperture_count: 1,
    aperture_phys_addr: 0x2_0000_0000,
    aperture_size: 0x10_4000,
    plane_count: 4,
    plane_stride: 0x4_0000,
    broadcast: Field {
        offset: 0x10_000c,
        mask: 0x1,
        value: 0x1,
    },
    cache_status: Field {
        offset: 0x1c00,
        mask: 0x1f,
        value: 0x0,
    },
    // T2: `PLANE_CACHE_STATUS` and the two count fields of the T8103.
    cache_counts: CacheCounts {
        offset: 0x1c04,
        data_shift: 10,
        tag_shift: 5,
    },
    lower_limit: Field {
        offset: 0x680,
        mask: 0xffff_ffff,
        value: 0,
    },
    upper_limit: Field {
        offset: 0x684,
        mask: 0xffff_ffff,
        value: 0,
    },
    enable: Field {
        offset: 0x688,
        mask: 0x1,
        value: 0x1,
    },
    lock: Field {
        offset: 0x68c,
        mask: 0x1,
        value: 0x1,
    },
    page_size_shift: 14,
    plane_words: M1_PLANE_WORDS,
};

/// The DRAM configuration registers of the DCS blocks, as far as the
/// model has them (card #2736): where the blocks are, and the two registers
/// of each block with the value that each reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DcsLayout {
    /// The address of block 0: `reg` 2 of `/arm-io/mcc`.
    pub phys_addr: u64,
    pub block_count: u32,
    pub block_stride: u32,
    /// `DRAMCFG0`: its offset in a block and the value it reads. The mask
    /// is the whole word.
    pub dramcfg0: Field,
    /// `DRAMCFG1`.
    pub dramcfg1: Field,
}

/// The DCS blocks of the T8103: the base and the count from the trace of
/// MC6k, the stride, the offsets and the default values from m1n1 v1.9.9
/// (T2, `src/mcc.c`). TR: see the module's text.
pub const M1_DCS: DcsLayout = DcsLayout {
    phys_addr: 0x2_0020_0000,
    block_count: 8,
    block_stride: 0x4_0000,
    dramcfg0: Field {
        offset: 0xdc4,
        mask: 0xffff_ffff,
        value: 0x0813_057f,
    },
    dramcfg1: Field {
        offset: 0xdbc,
        mask: 0xffff_ffff,
        value: 0x0180_0180,
    },
};

impl DcsLayout {
    /// The two registers of every block, in the order of the blocks: the
    /// address of each on the bus and its device. The size of each is
    /// [`DramCfg::SIZE`].
    pub fn registers(&self) -> Vec<(u64, DramCfg)> {
        let mut registers = Vec::new();
        for block in 0..self.block_count {
            let base = self.phys_addr + u64::from(block) * u64::from(self.block_stride);
            for (name, field) in [("DRAMCFG0", self.dramcfg0), ("DRAMCFG1", self.dramcfg1)] {
                registers.push((
                    base + field.offset,
                    DramCfg {
                        name,
                        block,
                        offset: field.offset,
                        value: field.value & field.mask,
                        seen: [false; 2],
                    },
                ));
            }
        }
        registers
    }
}

/// One DRAM configuration register of one DCS block (card #2736): a word
/// that reads its value and drops a write (TR).
pub struct DramCfg {
    name: &'static str,
    block: u32,
    offset: u64,
    value: u32,
    /// Whether the first read and the first write were logged.
    seen: [bool; 2],
}

impl DramCfg {
    /// The size of the register on the bus.
    pub const SIZE: u64 = 4;

    fn trace(&mut self, write: bool) {
        if !std::mem::replace(&mut self.seen[usize::from(write)], true) {
            log::info!(
                "apple: the guest {} {} of the memory controller's DCS block {} (offset \
                 {:#x}) first{}",
                if write { "writes" } else { "reads" },
                self.name,
                self.block,
                self.offset,
                if write { ": dropped" } else { "" }
            );
        }
    }
}

impl BusDevice for DramCfg {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        self.trace(false);
        let word = self.value.to_le_bytes();
        for (index, byte) in data.iter_mut().enumerate() {
            *byte = usize::try_from(offset)
                .ok()
                .and_then(|offset| word.get(offset.checked_add(index)?))
                .copied()
                .unwrap_or(0);
        }
    }

    fn write(&mut self, _offset: u64, _data: &[u8]) {
        self.trace(true);
    }
}

/// The CTRR registers of a plane, in the order of [`Plane`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ctrr {
    Lower,
    Upper,
    Enable,
    Lock,
}

/// What an aligned 32-bit word of the aperture is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Register {
    Ctrr(usize, Ctrr),
    /// The cache enable of a plane (`cache-status-reg-offset`).
    CacheStatus(usize),
    /// The counts of the ways of a plane that are on.
    CacheCounts(usize),
    Broadcast,
    /// A word of [`Layout::plane_words`]: the plane and the word's index.
    PlaneWord(usize, usize),
}

/// The CTRR registers of one plane.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Plane {
    lower: u32,
    upper: u32,
    enable: u32,
    lock: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct State {
    planes: Vec<Plane>,
    broadcast: u32,
    /// The words of [`Layout::plane_words`] of each plane. A snapshot from
    /// before card #2730 has none: it restores the layout's values.
    #[serde(default)]
    plane_words: Vec<Vec<u32>>,
    /// The cache enable of each plane. A snapshot from before card #2739
    /// has none: it restores the layout's value.
    #[serde(default)]
    cache: Vec<u32>,
}

impl State {
    /// The state at reset.
    fn reset(layout: &Layout) -> Self {
        let planes = layout.plane_count as usize;
        Self {
            planes: vec![
                Plane {
                    lower: layout.lower_limit.value & layout.lower_limit.mask,
                    upper: layout.upper_limit.value & layout.upper_limit.mask,
                    ..Plane::default()
                };
                planes
            ],
            broadcast: 0,
            plane_words: vec![layout.plane_words.words.to_vec(); planes],
            cache: vec![layout.cache_status.value & layout.cache_status.mask; planes],
        }
    }
}

/// The lock block of one aperture.
pub struct AmccLock {
    layout: Layout,
    state: State,
    /// Offsets with no register whose first access was logged.
    unknown: BTreeSet<u64>,
    /// Registers whose first read or write was logged.
    seen: BTreeSet<(u64, bool)>,
    id: String,
}

impl AmccLock {
    pub fn new(layout: Layout) -> Self {
        Self {
            layout,
            state: State::reset(&layout),
            unknown: BTreeSet::new(),
            seen: BTreeSet::new(),
            id: format!("apple/amcc@{:x}", layout.aperture_phys_addr),
        }
    }

    /// The size of the block on the bus: the aperture.
    pub fn size(&self) -> u64 {
        u64::from(self.layout.aperture_size)
    }

    /// Whether the plane's CTRR registers are locked.
    pub fn locked(&self, plane: usize) -> bool {
        self.state
            .planes
            .get(plane)
            .is_some_and(|p| self.is_locked(p))
    }

    fn is_locked(&self, plane: &Plane) -> bool {
        plane.lock & self.layout.lock.mask == self.layout.lock.value & self.layout.lock.mask
    }

    fn register(&self, offset: u64) -> Option<Register> {
        let layout = &self.layout;
        if offset == layout.broadcast.offset {
            return Some(Register::Broadcast);
        }
        let stride = u64::from(layout.plane_stride);
        let plane = (offset / stride) as usize;
        if plane >= layout.plane_count as usize {
            return None;
        }
        let at = offset % stride;
        let ctrr = [
            (layout.lower_limit.offset, Ctrr::Lower),
            (layout.upper_limit.offset, Ctrr::Upper),
            (layout.enable.offset, Ctrr::Enable),
            (layout.lock.offset, Ctrr::Lock),
        ];
        if let Some((_, reg)) = ctrr.iter().find(|(offset, _)| *offset == at) {
            return Some(Register::Ctrr(plane, *reg));
        }
        if at == layout.cache_status.offset {
            return Some(Register::CacheStatus(plane));
        }
        if at == layout.cache_counts.offset {
            return Some(Register::CacheCounts(plane));
        }
        layout
            .plane_words
            .index(at)
            .map(|index| Register::PlaneWord(plane, index))
    }

    fn slot(plane: &mut Plane, reg: Ctrr) -> &mut u32 {
        match reg {
            Ctrr::Lower => &mut plane.lower,
            Ctrr::Upper => &mut plane.upper,
            Ctrr::Enable => &mut plane.enable,
            Ctrr::Lock => &mut plane.lock,
        }
    }

    fn trace(&mut self, offset: u64, write: bool) {
        if self.seen.insert((offset, write)) {
            log::info!(
                "apple: the guest {} the memory controller's lock block at offset {offset:#x} \
                 first",
                if write { "writes" } else { "reads" }
            );
        }
    }

    fn unknown(&mut self, offset: u64, write: bool) {
        if self.unknown.insert(offset) {
            log::info!(
                "apple: the guest {} the memory controller's lock block at offset {offset:#x}, \
                 which no property of /chosen/lock-regs names",
                if write { "writes" } else { "reads" }
            );
        }
    }

    /// The 32-bit register at the aligned `offset`.
    fn read_word(&mut self, offset: u64) -> u32 {
        if self.register(offset).is_none() {
            self.unknown(offset, false);
            return 0;
        }
        self.trace(offset, false);
        self.peek(offset)
    }

    fn write_word(&mut self, offset: u64, value: u32) {
        let Some(register) = self.register(offset) else {
            self.unknown(offset, true);
            return;
        };
        self.trace(offset, true);
        log::debug!("apple: memory controller lock block {offset:#x} <- {value:#x}");
        let planes = self.layout.plane_count as usize;
        // Under the broadcast, a write of plane 0 is a write of the same
        // register of every plane.
        let (plane, targets) = match register {
            Register::Broadcast => {
                self.state.broadcast = value;
                return;
            }
            Register::CacheCounts(_) => return,
            Register::CacheStatus(plane)
            | Register::PlaneWord(plane, _)
            | Register::Ctrr(plane, _) => {
                if plane == 0 && self.broadcasts() {
                    (plane, 0..planes)
                } else {
                    (plane, plane..plane + 1)
                }
            }
        };
        for target in targets {
            match register {
                Register::CacheStatus(_) => {
                    self.state.cache[target] = value & self.layout.cache_status.mask;
                }
                Register::PlaneWord(_, index) => self.state.plane_words[target][index] = value,
                Register::Ctrr(_, reg) => {
                    if self.is_locked(&self.state.planes[target]) {
                        let at =
                            offset + (target - plane) as u64 * u64::from(self.layout.plane_stride);
                        log::info!(
                            "apple: the guest writes the CTRR register at offset {at:#x} of a \
                             locked plane of the memory controller: dropped"
                        );
                        continue;
                    }
                    *Self::slot(&mut self.state.planes[target], reg) = value;
                }
                Register::Broadcast | Register::CacheCounts(_) => {}
            }
        }
    }

    /// Whether the broadcast register holds its value under its mask.
    fn broadcasts(&self) -> bool {
        let field = &self.layout.broadcast;
        field.mask != 0 && self.state.broadcast & field.mask == field.value & field.mask
    }
}

impl BusDevice for AmccLock {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let first = offset & !3;
        let last = (offset + data.len().max(1) as u64 - 1) & !3;
        let mut bytes = Vec::with_capacity((last - first + 4) as usize);
        let mut word = first;
        while word <= last {
            bytes.extend(self.read_word(word).to_le_bytes());
            word += 4;
        }
        let skip = (offset - first) as usize;
        data.copy_from_slice(&bytes[skip..skip + data.len()]);
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        let first = offset & !3;
        let skip = (offset - first) as usize;
        let last = (offset + data.len().max(1) as u64 - 1) & !3;
        let mut word = first;
        while word <= last {
            // A partial write merges into what the register reads.
            let mut bytes = self.peek(word).to_le_bytes();
            for (index, byte) in bytes.iter_mut().enumerate() {
                let at = (word - first) as usize + index;
                if at >= skip && at - skip < data.len() {
                    *byte = data[at - skip];
                }
            }
            self.write_word(word, u32::from_le_bytes(bytes));
            word += 4;
        }
    }
}

impl AmccLock {
    /// What the register at `offset` holds, without logging an access.
    fn peek(&self, offset: u64) -> u32 {
        match self.register(offset) {
            Some(Register::Broadcast) => self.state.broadcast,
            Some(Register::Ctrr(plane, reg)) => {
                let mut plane = self.state.planes[plane];
                *Self::slot(&mut plane, reg)
            }
            Some(Register::PlaneWord(plane, index)) => self.state.plane_words[plane][index],
            Some(Register::CacheStatus(plane)) => self.state.cache[plane],
            Some(Register::CacheCounts(plane)) => {
                let ways = self.state.cache[plane];
                ways << self.layout.cache_counts.data_shift
                    | ways << self.layout.cache_counts.tag_shift
            }
            None => 0,
        }
    }
}

impl Resettable for AmccLock {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.state = State::reset(&self.layout);
        Ok(())
    }
}

impl Snapshot for AmccLock {
    fn state_id(&self) -> String {
        self.id.clone()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        super::save_json(&self.id, &self.state)
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        let id = self.id.clone();
        let mut restored: State = super::load_json(&id, state)?;
        if restored.plane_words.is_empty() {
            restored.plane_words = State::reset(&self.layout).plane_words;
        }
        if restored.cache.is_empty() {
            restored.cache = State::reset(&self.layout).cache;
        }
        if restored.cache.len() != self.layout.plane_count as usize {
            return Err(DeviceError::State(format!(
                "{id}: {} cache enables, the block has {} planes",
                restored.cache.len(),
                self.layout.plane_count
            )));
        }
        let words = self.layout.plane_words.words.len();
        if restored.plane_words.len() != restored.planes.len()
            || restored
                .plane_words
                .iter()
                .any(|plane| plane.len() != words)
        {
            return Err(DeviceError::State(format!(
                "{id}: the words of the planes do not fit the block's {words} of each plane"
            )));
        }
        if restored.planes.len() != self.layout.plane_count as usize {
            return Err(DeviceError::State(format!(
                "{id}: {} planes, the block has {}",
                restored.planes.len(),
                self.layout.plane_count
            )));
        }
        self.state = restored;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
