//! The space manager and the reaper as the reader finds them (AW2 and AW9
//! of the design; the reference, pages 159 to 168).
//!
//! The reference gives these layouts and no rule for them (TD2). The
//! rules that the writer follows and the checker checks come from the open
//! implementations linux-apfs-rw and apfsprogs, which MQ13 allows to read
//! for facts (GPL-2.0, read and not copied). Each fact taken from them is
//! a line of [`FACTS`] and is named where it is used. What neither says is
//! a line of [`super::OPEN`] (MU20).

use super::object::Header;
use super::{u16_at, u32_at, u64_at};

/// The facts of the space manager and the reaper that the reference does
/// not give, each with its source in apfsprogs (MQ13). Read on 2026-12-13
/// from github.com/linux-apfs/apfsprogs: `mkapfs/spaceman.c`,
/// `mkapfs/super.c`, `mkapfs/btree.c`, `apfsck/spaceman.c`,
/// `apfsck/super.c` (`parse_reaper`), `lib/parameters.c` and
/// `include/apfs/raw.h`.
pub const FACTS: &[&str] = &[
    "S1 a chunk is the blocks one bitmap block maps: sm_blocks_per_chunk is eight times the block size (apfsck parse_spaceman_chunk_counts)",
    "S2 sm_chunks_per_cib is what a chunk-info block holds after its 40-byte header, at 32 bytes a chunk_info_t; sm_cibs_per_cab what a CIB address block holds after its 40-byte header, at 8 bytes an address (apfsck parse_spaceman_chunk_counts)",
    "S3 a device's sm_chunk_count, sm_cib_count and sm_cab_count follow from its block count, rounded up at each step, and a device whose CIBs fit one CAB has none: its CIB addresses are in the space manager (apfsck parse_spaceman_device)",
    "S4 the space manager lists each device's CIB or CAB addresses as an array of 64-bit addresses at sm_addr_offset of the device, past the structure, aligned to eight bytes and inside the object (apfsck spaceman_val_from_off)",
    "S5 a chunk-info block and a CIB address block are physical objects of types OBJECT_TYPE_SPACEMAN_CIB and OBJECT_TYPE_SPACEMAN_CAB, subtype zero, each with its index, full but for the last, their chunks consecutive from block zero, no transaction above the space manager's, and each the newest transaction of what it holds (apfsck parse_chunk_info_block, parse_cib_addr_block)",
    "S6 a chunk-info entry's ci_block_count is a whole chunk but for the device's last chunk, ci_xid is not zero, ci_bitmap_addr is zero for a chunk whose blocks are all free and otherwise a block of the internal pool, and ci_free_count counts the zero bits of its bitmap (apfsck parse_chunk_info, read_chunk_bitmap)",
    "S7 a device's sm_free_count is the sum of its chunks' ci_free_count (apfsck parse_spaceman_device)",
    "S8 the bitmap marks block zero, the whole checkpoint descriptor and data areas, the internal pool and its bitmap blocks, every physical object, every block an object map entry names, the file extents and the blocks of the free queues (apfsck container_bmap_mark_as_used and its callers)",
    "S9 the internal pool holds 3 times the sum of the chunk, CIB and CAB counts of the devices in blocks (apfsck check_internal_pool; mkapfs set_spaceman_info)",
    "S10 the internal pool's bitmap is sm_ip_bm_size_in_blocks blocks, the pool's block count over the bits of a block rounded up, and sm_ip_bm_block_count is 16 times that: a ring of 16 copies at sm_ip_bm_base (apfsck check_spaceman, parse_ip_bitmap_list)",
    "S11 the ring's blocks not in use form a list: sm_ip_bm_free_head, each entry of the 16-bit array at sm_ip_bm_free_next_offset naming the next, sm_ip_bm_free_tail, whose entry is 0xffff; a block in use has 0xffff; the array at sm_ip_bitmap_offset names, for each block of the current bitmap, its block in the ring; the array of 64-bit transactions at sm_ip_bm_xid_offset has one per bitmap block (apfsck check_ip_free_next, parse_ip_bitmap_list, check_internal_pool)",
    "S12 the internal pool's current bitmap marks the chunk bitmaps, the CIBs and the CABs of the devices, which lie in the pool, and the blocks of the internal-pool free queue (apfsck read_chunk_bitmap, ip_bmap_mark_as_used)",
    "S13 sm_ip_bm_tx_multiplier is SPACEMAN_IP_BM_TX_MULTIPLIER, 16 (apfsck check_internal_pool)",
    "S14 sm_flags holds only SM_FLAG_VERSIONED; a space manager without it ends before sm_version, so its arrays may start at sm_version's offset, 336 (apfsck check_spaceman; mkapfs BITMAP_XID_OFF, 0x150); with it, sm_struct_size is the size of the whole structure",
    "S15 the free queues of the internal pool and of the main device are ephemeral B-trees of subtype OBJECT_TYPE_SPACEMAN_FREE_QUEUE, flags BTREE_EPHEMERAL and BTREE_ALLOW_GHOSTS, with keys spaceman_free_queue_key_t of 16 bytes and values of 8 (a ghost for one block); sfq_count counts their blocks and sfq_oldest_xid is their oldest transaction, zero when empty; the third queue is zero without Fusion; sfq_pad16, sfq_pad32 and sfq_reserved are zero (mkapfs make_empty_btree_root, set_empty_btree_info; apfsck check_spaceman_free_queues)",
    "S16 sfq_tree_node_limit of the main queue is a function of the device's blocks: 1 + (blocks - 1) / 4544 below 2^18 blocks, 116 + (blocks - 261281) / 2272 below 2^20, else 512; of the internal pool's queue, 3 (chunks + 751) / 1127 - 1 of the total chunk count; either is 3 where the formula gives 2 (lib/parameters.c, measured by apfsprogs from Apple's newfs_apfs)",
    "S17 an empty reaper has nr_next_reap_id 1, nr_flags NR_BHM_FLAG, nr_state_buffer_size the block less the 112 bytes of nx_reaper_phys_t, and every other field and the state buffer zero; NR_BHM_FLAG is always set, and only NR_BHM_FLAG and NR_CONTINUE are defined (mkapfs make_empty_reaper; apfsck parse_reaper)",
    "S18 the checkpoint of a new container holds the reaper, the space manager and the two free queue roots as ephemeral objects in its data area (mkapfs make_cpoint_map_block)",
    "S19 the blocks of the two checkpoint areas are a function of the container's blocks, in steps from 8 and 52 blocks for the smallest container to 280 and 27672 at 50 GiB and more (mkapfs cpoint_desc_blocks and cpoint_data_blocks, measured by apfsprogs from Apple's newfs_apfs, whose author says that above 1 GiB they are not exact and that Apple's fsck asks no size)",
];

/// The object types of the space manager's parts and the reaper's list
/// (page 15).
pub const OBJECT_TYPE_SPACEMAN_CAB: u32 = 0x06;
pub const OBJECT_TYPE_SPACEMAN_CIB: u32 = 0x07;
pub const OBJECT_TYPE_SPACEMAN_BITMAP: u32 = 0x08;
pub const OBJECT_TYPE_SPACEMAN_FREE_QUEUE: u32 = 0x09;
pub const OBJECT_TYPE_NX_REAP_LIST: u32 = 0x12;

/// The devices and the free queues (page 160).
pub const SD_MAIN: usize = 0;
pub const SD_TIER2: usize = 1;
pub const SD_COUNT: usize = 2;
pub const SFQ_IP: usize = 0;
pub const SFQ_MAIN: usize = 1;
pub const SFQ_TIER2: usize = 2;
pub const SFQ_COUNT: usize = 3;

pub const SM_FLAG_VERSIONED: u32 = 1;
pub const SM_FLAGS_VALID_MASK: u32 = SM_FLAG_VERSIONED;
pub const SPACEMAN_IP_BM_TX_MULTIPLIER: u32 = 16;
pub const SPACEMAN_IP_BM_INDEX_INVALID: u16 = 0xffff;
pub const SPACEMAN_IP_BM_BLOCK_COUNT_MAX: u32 = 0xfffe;
/// The copies of the internal pool's bitmap in its ring (S10).
pub const IP_BM_COPIES: u32 = 16;

pub const NR_BHM_FLAG: u32 = 1;
pub const NR_CONTINUE: u32 = 2;
pub const NR_FLAGS_VALID_MASK: u32 = NR_BHM_FLAG | NR_CONTINUE;

/// The sizes of the layouts (pages 159 to 166).
pub const DEVICE_AT: usize = 48;
pub const DEVICE_LEN: usize = 48;
pub const FQ_AT: usize = 200;
pub const FQ_LEN: usize = 40;
/// `spaceman_phys_t` up to `sm_ip_bm_free_next_offset`: the structure
/// without `sm_version` and what follows it (S14).
pub const STRUCT_LEN: usize = 336;
/// `spaceman_phys_t` whole, with `sm_datazone`: two devices of eight
/// allocation zones of 136 bytes.
pub const STRUCT_LEN_VERSIONED: usize = 344 + SD_COUNT * 8 * 136;
pub const CIB_HEADER_LEN: usize = 40;
pub const CAB_HEADER_LEN: usize = 40;
pub const CHUNK_INFO_LEN: usize = 32;
pub const REAPER_LEN: usize = 112;
/// `spaceman_free_queue_key_t` and its value (page 162).
pub const FQ_KEY_LEN: u32 = 16;
pub const FQ_VAL_LEN: u32 = 8;

/// Blocks a chunk maps (S1).
pub fn blocks_per_chunk(bs: u32) -> u64 {
    8 * u64::from(bs)
}

/// Chunks a chunk-info block holds (S2).
pub fn chunks_per_cib(bs: u32) -> u32 {
    (bs - CIB_HEADER_LEN as u32) / CHUNK_INFO_LEN as u32
}

/// CIB addresses a CIB address block holds (S2).
pub fn cibs_per_cab(bs: u32) -> u32 {
    (bs - CAB_HEADER_LEN as u32) / 8
}

/// The chunk, CIB and CAB counts of a device of `blocks` (S3).
pub fn device_counts(bs: u32, blocks: u64) -> (u64, u64, u64) {
    let chunks = blocks.div_ceil(blocks_per_chunk(bs));
    let cibs = chunks.div_ceil(u64::from(chunks_per_cib(bs)));
    let cabs = match cibs.div_ceil(u64::from(cibs_per_cab(bs))) {
        1 => 0,
        n => n,
    };
    (chunks, cibs, cabs)
}

/// The blocks of the internal pool (S9).
pub fn ip_blocks(chunks: u64, cibs: u64, cabs: u64) -> u64 {
    3 * (chunks + cibs + cabs)
}

/// `sfq_tree_node_limit` of the main device's free queue (S16).
pub fn main_fq_node_limit(blocks: u64) -> u16 {
    let n = if blocks < 0x40000 {
        1 + blocks.saturating_sub(1) / 4544
    } else if blocks < 0x10_0000 {
        116 + (blocks - 261_281) / 2272
    } else {
        512
    };
    if n == 2 { 3 } else { n as u16 }
}

/// `sfq_tree_node_limit` of the internal pool's free queue (S16).
pub fn ip_fq_node_limit(chunks: u64) -> u16 {
    let n = (3 * (chunks + 751) / 1127).saturating_sub(1);
    if n == 2 { 3 } else { n as u16 }
}

/// `spaceman_device_t` (page 160).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Device {
    pub block_count: u64,
    pub chunk_count: u64,
    pub cib_count: u32,
    pub cab_count: u32,
    pub free_count: u64,
    pub addr_offset: u32,
    pub reserved: u32,
    pub reserved2: u64,
}

/// `spaceman_free_queue_t` (page 160).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FreeQueue {
    pub count: u64,
    pub tree_oid: u64,
    pub oldest_xid: u64,
    pub node_limit: u16,
    pub pad16: u16,
    pub pad32: u32,
    pub reserved: u64,
}

/// `spaceman_phys_t` (page 159) as the reader finds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spaceman {
    pub header: Header,
    pub block_size: u32,
    pub blocks_per_chunk: u32,
    pub chunks_per_cib: u32,
    pub cibs_per_cab: u32,
    pub dev: [Device; SD_COUNT],
    pub flags: u32,
    pub ip_bm_tx_multiplier: u32,
    pub ip_block_count: u64,
    pub ip_bm_size_in_blocks: u32,
    pub ip_bm_block_count: u32,
    pub ip_bm_base: u64,
    pub ip_base: u64,
    pub fs_reserve_block_count: u64,
    pub fs_reserve_alloc_count: u64,
    pub fq: [FreeQueue; SFQ_COUNT],
    pub ip_bm_free_head: u16,
    pub ip_bm_free_tail: u16,
    pub ip_bm_xid_offset: u32,
    pub ip_bitmap_offset: u32,
    pub ip_bm_free_next_offset: u32,
    pub version: u32,
    pub struct_size: u32,
}

impl Spaceman {
    pub fn read(b: &[u8]) -> Result<Spaceman, String> {
        if b.len() < STRUCT_LEN {
            return Err(format!(
                "a space manager of {} bytes is shorter than its structure",
                b.len()
            ));
        }
        let dev = |i: usize| {
            let at = DEVICE_AT + DEVICE_LEN * i;
            Device {
                block_count: u64_at(b, at),
                chunk_count: u64_at(b, at + 8),
                cib_count: u32_at(b, at + 16),
                cab_count: u32_at(b, at + 20),
                free_count: u64_at(b, at + 24),
                addr_offset: u32_at(b, at + 32),
                reserved: u32_at(b, at + 36),
                reserved2: u64_at(b, at + 40),
            }
        };
        let fq = |i: usize| {
            let at = FQ_AT + FQ_LEN * i;
            FreeQueue {
                count: u64_at(b, at),
                tree_oid: u64_at(b, at + 8),
                oldest_xid: u64_at(b, at + 16),
                node_limit: u16_at(b, at + 24),
                pad16: u16_at(b, at + 26),
                pad32: u32_at(b, at + 28),
                reserved: u64_at(b, at + 32),
            }
        };
        let flags = u32_at(b, 144);
        let versioned = flags & SM_FLAG_VERSIONED != 0;
        Ok(Spaceman {
            header: Header::read(b)?,
            block_size: u32_at(b, 32),
            blocks_per_chunk: u32_at(b, 36),
            chunks_per_cib: u32_at(b, 40),
            cibs_per_cab: u32_at(b, 44),
            dev: [dev(SD_MAIN), dev(SD_TIER2)],
            flags,
            ip_bm_tx_multiplier: u32_at(b, 148),
            ip_block_count: u64_at(b, 152),
            ip_bm_size_in_blocks: u32_at(b, 160),
            ip_bm_block_count: u32_at(b, 164),
            ip_bm_base: u64_at(b, 168),
            ip_base: u64_at(b, 176),
            fs_reserve_block_count: u64_at(b, 184),
            fs_reserve_alloc_count: u64_at(b, 192),
            fq: [fq(SFQ_IP), fq(SFQ_MAIN), fq(SFQ_TIER2)],
            ip_bm_free_head: u16_at(b, 320),
            ip_bm_free_tail: u16_at(b, 322),
            ip_bm_xid_offset: u32_at(b, 324),
            ip_bitmap_offset: u32_at(b, 328),
            ip_bm_free_next_offset: u32_at(b, 332),
            version: if versioned { u32_at(b, 336) } else { 0 },
            struct_size: if versioned { u32_at(b, 340) } else { 0 },
        })
    }

    /// The bytes of the structure, before which no array may start (S14).
    pub fn struct_len(&self) -> usize {
        if self.flags & SM_FLAG_VERSIONED != 0 {
            STRUCT_LEN_VERSIONED
        } else {
            STRUCT_LEN
        }
    }
}

/// `nx_reaper_phys_t` (page 164).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reaper {
    pub header: Header,
    pub next_reap_id: u64,
    pub completed_id: u64,
    pub head: u64,
    pub tail: u64,
    pub flags: u32,
    pub rlcount: u32,
    pub kind: u32,
    pub size: u32,
    pub fs_oid: u64,
    pub oid: u64,
    pub xid: u64,
    pub nrle_flags: u32,
    pub state_buffer_size: u32,
}

impl Reaper {
    pub fn read(b: &[u8]) -> Result<Reaper, String> {
        if b.len() < REAPER_LEN {
            return Err(format!(
                "a reaper of {} bytes is shorter than its structure",
                b.len()
            ));
        }
        Ok(Reaper {
            header: Header::read(b)?,
            next_reap_id: u64_at(b, 32),
            completed_id: u64_at(b, 40),
            head: u64_at(b, 48),
            tail: u64_at(b, 56),
            flags: u32_at(b, 64),
            rlcount: u32_at(b, 68),
            kind: u32_at(b, 72),
            size: u32_at(b, 76),
            fs_oid: u64_at(b, 80),
            oid: u64_at(b, 88),
            xid: u64_at(b, 96),
            nrle_flags: u32_at(b, 104),
            state_buffer_size: u32_at(b, 108),
        })
    }
}

/// A set of blocks as ranges `(first, count)`, for the blocks in use.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Blocks {
    ranges: Vec<(u64, u64)>,
    merged: bool,
}

impl Blocks {
    pub fn new() -> Blocks {
        Blocks::default()
    }

    /// Add `count` blocks from `first`. A block added twice is in the set
    /// once: a clone's extents and an object map's versions share blocks.
    pub fn add(&mut self, first: u64, count: u64) {
        if count > 0 {
            self.ranges.push((first, count));
            self.merged = false;
        }
    }

    /// The ranges, sorted, without overlap or contact.
    pub fn ranges(&mut self) -> &[(u64, u64)] {
        if !self.merged {
            self.ranges.sort();
            let mut out: Vec<(u64, u64)> = Vec::with_capacity(self.ranges.len());
            for &(s, n) in &self.ranges {
                let e = s.saturating_add(n);
                match out.last_mut() {
                    Some((ls, ln)) if s <= *ls + *ln => {
                        *ln = (*ln).max(e - *ls);
                    }
                    _ => out.push((s, n)),
                }
            }
            self.ranges = out;
            self.merged = true;
        }
        &self.ranges
    }

    /// The number of blocks in the set.
    pub fn count(&mut self) -> u64 {
        self.ranges().iter().map(|(_, n)| n).sum()
    }

    /// The bitmap of the `count` blocks from `first`, one bit a block, the
    /// first block the lowest bit of the first byte, in `len` bytes; `None`
    /// when none of them is in the set.
    pub fn bitmap(&mut self, first: u64, count: u64, len: usize) -> Option<Vec<u8>> {
        let end = first + count;
        let ranges = self.ranges();
        let from = ranges.partition_point(|(s, n)| s + n <= first);
        let mut out: Option<Vec<u8>> = None;
        for &(s, n) in &ranges[from..] {
            if s >= end {
                break;
            }
            let a = s.max(first) - first;
            let b = (s + n).min(end) - first;
            let bits = out.get_or_insert_with(|| vec![0; len]);
            for i in a..b {
                bits[(i / 8) as usize] |= 1 << (i % 8);
            }
        }
        out
    }
}

/// The ones in a bitmap.
pub fn ones(bits: &[u8]) -> u64 {
    bits.iter().map(|b| u64::from(b.count_ones())).sum()
}
