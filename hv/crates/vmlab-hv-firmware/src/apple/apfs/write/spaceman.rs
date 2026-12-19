//! The space manager, its free queues and the reaper (AW2 and AW9 of the
//! design; card MC12b2; the reference, pages 159 to 168, layouts only).
//!
//! The rules are the facts S1 to S18 of [`super::super::spaceman::FACTS`],
//! read in apfsprogs (MQ13) and named here where each is used. What no
//! text gives is a line of [`super::super::OPEN`] (O30 to O36).
//!
//! What the writer makes, on a container of one device (no Fusion, so the
//! tier-2 device and its free queue are zero, S15):
//!
//! - The space manager is the form without SM_FLAG_VERSIONED (S14, O30),
//!   its arrays after the structure in this order (O31): the transaction of
//!   each block of the internal pool's bitmap, the ring index of each block
//!   of the current bitmap, the ring's free list, and the main device's CIB
//!   (or CAB) addresses (S4, S11). It is as many blocks as these need.
//! - The internal pool's bitmap ring of 16 copies (S10) and the internal
//!   pool (S9) lie together after the checkpoint areas, the ring first
//!   ([`Plan`]). The current bitmap is the first copy of the ring; the
//!   other copies are zero and form the free list (S11).
//! - In the internal pool, in this order (O32): a bitmap block for each
//!   chunk that holds a block in use, the chunk-info blocks, the CIB
//!   address blocks (S5, S6, S12). A chunk of free blocks has no bitmap.
//! - The bitmap marks the blocks the caller says are in use, and the ring
//!   and the internal pool whole (S8).
//! - The free queues of the internal pool and of the main device are empty
//!   ephemeral B-trees (S15), their node limits from S16 (O33).
//! - The reaper is empty (S17, O34).

use super::super::btree::{BTREE_ALLOW_GHOSTS, INFO_LEN};
use super::super::check::{fail, rules};
use super::super::object::{self, OBJ_EPHEMERAL, OBJ_PHYSICAL, OBJECT_TYPE_NX_REAPER, Storage};
use super::super::spaceman::{
    self as sm, Blocks, CAB_HEADER_LEN, CHUNK_INFO_LEN, CIB_HEADER_LEN, DEVICE_AT, FQ_AT,
    FQ_KEY_LEN, FQ_LEN, FQ_VAL_LEN, IP_BM_COPIES, NR_BHM_FLAG, OBJECT_TYPE_SPACEMAN_CAB,
    OBJECT_TYPE_SPACEMAN_CIB, OBJECT_TYPE_SPACEMAN_FREE_QUEUE, REAPER_LEN, SD_MAIN, SD_TIER2,
    SFQ_IP, SFQ_MAIN, SPACEMAN_IP_BM_BLOCK_COUNT_MAX, SPACEMAN_IP_BM_INDEX_INVALID,
    SPACEMAN_IP_BM_TX_MULTIPLIER, STRUCT_LEN,
};
use super::btree::{self, TreeSpec};
use super::{put16, put32, put64};

/// Where the space manager's parts go, computed from the container's size
/// before any other block is placed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub block_size: u32,
    pub block_count: u64,
    pub chunks: u64,
    pub cibs: u64,
    pub cabs: u64,
    /// `sm_ip_bm_size_in_blocks`: one copy of the internal pool's bitmap.
    pub ip_bm_size: u32,
    pub ip_bm_base: u64,
    pub ip_base: u64,
    pub ip_blocks: u64,
    /// The space manager's size in bytes, a whole number of blocks.
    pub spaceman_len: usize,
}

/// The offsets of the arrays after the structure (O31).
struct Offsets {
    xid: usize,
    bitmap: usize,
    free_next: usize,
    main_addr: usize,
    tier2_addr: usize,
}

impl Plan {
    /// The space manager of a container of `block_count` blocks whose ring
    /// starts at `ip_bm_base`.
    pub fn new(block_size: u32, block_count: u64, ip_bm_base: u64) -> Result<Plan, String> {
        let (chunks, cibs, cabs) = sm::device_counts(block_size, block_count);
        let ip_blocks = sm::ip_blocks(chunks, cibs, cabs);
        let ip_bm_size = ip_blocks.div_ceil(sm::blocks_per_chunk(block_size));
        if ip_bm_size * u64::from(IP_BM_COPIES) > u64::from(SPACEMAN_IP_BM_BLOCK_COUNT_MAX) {
            return Err(fail(
                &rules::CONTAINER_SIZE,
                format!(
                    "a container of {block_count} blocks needs an internal pool bitmap ring longer than the space manager can name"
                ),
            ));
        }
        let mut plan = Plan {
            block_size,
            block_count,
            chunks,
            cibs,
            cabs,
            ip_bm_size: ip_bm_size as u32,
            ip_bm_base,
            ip_base: ip_bm_base + ip_bm_size * u64::from(IP_BM_COPIES),
            ip_blocks,
            spaceman_len: 0,
        };
        let o = plan.offsets();
        plan.spaceman_len = o.tier2_addr.next_multiple_of(block_size as usize);
        if plan.end() > block_count {
            return Err(fail(
                &rules::CONTAINER_SIZE,
                format!(
                    "the container of {block_count} blocks is full: its space manager's internal pool ends at block {}",
                    plan.end()
                ),
            ));
        }
        Ok(plan)
    }

    /// The first block after the internal pool.
    pub fn end(&self) -> u64 {
        self.ip_base + self.ip_blocks
    }

    /// The blocks of the ring of the internal pool's bitmaps.
    pub fn ip_bm_blocks(&self) -> u32 {
        self.ip_bm_size * IP_BM_COPIES
    }

    /// The space manager's blocks.
    pub fn spaceman_blocks(&self) -> u32 {
        (self.spaceman_len / self.block_size as usize) as u32
    }

    fn offsets(&self) -> Offsets {
        let size = self.ip_bm_size as usize;
        let xid = STRUCT_LEN;
        let bitmap = xid + 8 * size;
        let free_next = bitmap + (2 * size).next_multiple_of(8);
        let main_addr = free_next + 2 * self.ip_bm_blocks() as usize;
        let entries = if self.cabs > 0 { self.cabs } else { self.cibs } as usize;
        Offsets {
            xid,
            bitmap,
            free_next,
            main_addr,
            // The tier-2 device has no entry; its offset follows the main
            // device's array (O35).
            tier2_addr: main_addr + 8 * entries,
        }
    }
}

/// The identifiers and the transaction of what [`write`] makes.
#[derive(Clone, Copy, Debug)]
pub struct Objects {
    pub spaceman: u64,
    pub ip_free_queue: u64,
    pub main_free_queue: u64,
    pub xid: u64,
}

/// What [`write`] made: the ephemeral objects, for the checkpoint, and the
/// physical blocks with their addresses.
#[derive(Clone, Debug)]
pub struct Written {
    pub spaceman: Vec<u8>,
    pub ip_free_queue: Vec<u8>,
    pub main_free_queue: Vec<u8>,
    pub blocks: Vec<(u64, Vec<u8>)>,
    /// `sm_free_count` of the main device.
    pub free_count: u64,
}

/// Write the space manager of `plan` for the blocks in `used`, which must
/// hold every block of the container in use but the ring and the internal
/// pool; [`write`] adds those (S8).
pub fn write(plan: &Plan, used: &mut Blocks, o: &Objects) -> Result<Written, String> {
    let bs = plan.block_size;
    let bsu = bs as usize;
    let bpc = sm::blocks_per_chunk(bs);
    used.add(plan.ip_bm_base, u64::from(plan.ip_bm_blocks()));
    used.add(plan.ip_base, plan.ip_blocks);
    if let Some(&(s, n)) = used.ranges().last()
        && s + n > plan.block_count
    {
        return Err(fail(
            &rules::CONTAINER_SIZE,
            format!(
                "a block in use at {} is past the container's {} blocks",
                s + n - 1,
                plan.block_count
            ),
        ));
    }

    // The internal pool: the chunk bitmaps, then the CIBs, then the CABs
    // (S12, O32).
    let mut blocks: Vec<(u64, Vec<u8>)> = Vec::new();
    let mut next_ip = 0u64;
    let mut chunk_bitmap = vec![0u64; plan.chunks as usize];
    let mut chunk_free = vec![0u32; plan.chunks as usize];
    let mut free_count = 0u64;
    for c in 0..plan.chunks {
        let first = c * bpc;
        let count = bpc.min(plan.block_count - first);
        let free = match used.bitmap(first, count, bsu) {
            Some(bits) => {
                let addr = plan.ip_base + next_ip;
                next_ip += 1;
                chunk_bitmap[c as usize] = addr;
                let free = count - sm::ones(&bits);
                blocks.push((addr, bits));
                free
            }
            None => count,
        };
        chunk_free[c as usize] = free as u32;
        free_count += free;
    }
    let first_cib = plan.ip_base + next_ip;
    next_ip += plan.cibs;
    let first_cab = plan.ip_base + next_ip;
    next_ip += plan.cabs;
    debug_assert!(next_ip <= plan.ip_blocks);

    let cpc = u64::from(sm::chunks_per_cib(bs));
    for i in 0..plan.cibs {
        let addr = first_cib + i;
        let mut b = vec![0u8; bsu];
        let chunks = (i * cpc)..((i + 1) * cpc).min(plan.chunks);
        put32(&mut b, 32, i as u32);
        put32(&mut b, 36, (chunks.end - chunks.start) as u32);
        for (j, c) in chunks.enumerate() {
            let at = CIB_HEADER_LEN + CHUNK_INFO_LEN * j;
            let first = c * bpc;
            put64(&mut b, at, o.xid);
            put64(&mut b, at + 8, first);
            put32(&mut b, at + 16, bpc.min(plan.block_count - first) as u32);
            put32(&mut b, at + 20, chunk_free[c as usize]);
            put64(&mut b, at + 24, chunk_bitmap[c as usize]);
        }
        seal(
            &mut b,
            addr,
            o.xid,
            OBJ_PHYSICAL | OBJECT_TYPE_SPACEMAN_CIB,
            0,
        );
        blocks.push((addr, b));
    }
    let cpa = u64::from(sm::cibs_per_cab(bs));
    for i in 0..plan.cabs {
        let addr = first_cab + i;
        let mut b = vec![0u8; bsu];
        let cibs = (i * cpa)..((i + 1) * cpa).min(plan.cibs);
        put32(&mut b, 32, i as u32);
        put32(&mut b, 36, (cibs.end - cibs.start) as u32);
        for (j, cib) in cibs.enumerate() {
            put64(&mut b, CAB_HEADER_LEN + 8 * j, first_cib + cib);
        }
        seal(
            &mut b,
            addr,
            o.xid,
            OBJ_PHYSICAL | OBJECT_TYPE_SPACEMAN_CAB,
            0,
        );
        blocks.push((addr, b));
    }

    // The internal pool's current bitmap: the first copy of the ring
    // (S10, S11).
    let mut ip_used = Blocks::new();
    ip_used.add(0, next_ip);
    let ip_bits_len = plan.ip_bm_size as usize * bsu;
    let ip_bits = ip_used
        .bitmap(0, plan.ip_blocks, ip_bits_len)
        .unwrap_or_else(|| vec![0; ip_bits_len]);
    for (i, block) in ip_bits.chunks(bsu).enumerate() {
        blocks.push((plan.ip_bm_base + i as u64, block.to_vec()));
    }

    // The space manager.
    let off = plan.offsets();
    let mut b = vec![0u8; plan.spaceman_len];
    put32(&mut b, 32, bs);
    put32(&mut b, 36, bpc as u32);
    put32(&mut b, 40, cpc as u32);
    put32(&mut b, 44, cpa as u32);
    let main = DEVICE_AT + 48 * SD_MAIN;
    put64(&mut b, main, plan.block_count);
    put64(&mut b, main + 8, plan.chunks);
    put32(&mut b, main + 16, plan.cibs as u32);
    put32(&mut b, main + 20, plan.cabs as u32);
    put64(&mut b, main + 24, free_count);
    put32(&mut b, main + 32, off.main_addr as u32);
    put32(
        &mut b,
        DEVICE_AT + 48 * SD_TIER2 + 32,
        off.tier2_addr as u32,
    );
    // sm_flags zero: the form without SM_FLAG_VERSIONED (S14, O30).
    put32(&mut b, 148, SPACEMAN_IP_BM_TX_MULTIPLIER);
    put64(&mut b, 152, plan.ip_blocks);
    put32(&mut b, 160, plan.ip_bm_size);
    put32(&mut b, 164, plan.ip_bm_blocks());
    put64(&mut b, 168, plan.ip_bm_base);
    put64(&mut b, 176, plan.ip_base);
    for (q, oid, limit) in [
        (SFQ_IP, o.ip_free_queue, sm::ip_fq_node_limit(plan.chunks)),
        (
            SFQ_MAIN,
            o.main_free_queue,
            sm::main_fq_node_limit(plan.block_count),
        ),
    ] {
        let at = FQ_AT + FQ_LEN * q;
        put64(&mut b, at + 8, oid);
        put16(&mut b, at + 24, limit);
    }
    let size = plan.ip_bm_size as usize;
    let ring = plan.ip_bm_blocks() as usize;
    put16(&mut b, 320, size as u16);
    put16(&mut b, 322, (ring - 1) as u16);
    put32(&mut b, 324, off.xid as u32);
    put32(&mut b, 328, off.bitmap as u32);
    put32(&mut b, 332, off.free_next as u32);
    for i in 0..size {
        put64(&mut b, off.xid + 8 * i, o.xid);
        put16(&mut b, off.bitmap + 2 * i, i as u16);
    }
    for i in 0..ring {
        let next = if i < size || i == ring - 1 {
            SPACEMAN_IP_BM_INDEX_INVALID
        } else {
            (i + 1) as u16
        };
        put16(&mut b, off.free_next + 2 * i, next);
    }
    let (first, count) = if plan.cabs > 0 {
        (first_cab, plan.cabs)
    } else {
        (first_cib, plan.cibs)
    };
    for i in 0..count {
        put64(&mut b, off.main_addr + 8 * i as usize, first + i);
    }
    seal(
        &mut b,
        o.spaceman,
        o.xid,
        OBJ_EPHEMERAL | object::OBJECT_TYPE_SPACEMAN,
        0,
    );

    Ok(Written {
        spaceman: b,
        ip_free_queue: free_queue(bs, o.ip_free_queue, o.xid)?,
        main_free_queue: free_queue(bs, o.main_free_queue, o.xid)?,
        blocks,
        free_count,
    })
}

/// An empty free queue: an ephemeral root leaf with no record, of fixed
/// sizes, that allows ghosts (S15).
pub fn free_queue(bs: u32, oid: u64, xid: u64) -> Result<Vec<u8>, String> {
    let spec = TreeSpec {
        node_size: bs as usize,
        storage: Storage::Ephemeral,
        subtype: OBJECT_TYPE_SPACEMAN_FREE_QUEUE,
        fixed: Some((FQ_KEY_LEN as usize, FQ_VAL_LEN as usize)),
        xid,
        hashed: None,
    };
    let mut tree = btree::write(&spec, &[], &mut || Ok((oid, 0)))?;
    let mut root = tree.nodes.pop().map(|n| n.bytes).unwrap_or_default();
    let at = root.len() - INFO_LEN;
    let flags = u32::from_le_bytes(root[at..at + 4].try_into().unwrap_or_default());
    put32(&mut root, at, flags | BTREE_ALLOW_GHOSTS);
    object::seal_checksum(&mut root);
    Ok(root)
}

/// An empty reaper (S17).
pub fn reaper(bs: u32, oid: u64, xid: u64) -> Vec<u8> {
    let mut b = vec![0u8; bs as usize];
    put64(&mut b, 32, 1);
    put32(&mut b, 64, NR_BHM_FLAG);
    put32(&mut b, 108, bs - REAPER_LEN as u32);
    seal(&mut b, oid, xid, OBJ_EPHEMERAL | OBJECT_TYPE_NX_REAPER, 0);
    b
}

fn seal(b: &mut [u8], oid: u64, xid: u64, type_and_flags: u32, subtype: u32) {
    put64(b, 8, oid);
    put64(b, 16, xid);
    put32(b, 24, type_and_flags);
    put32(b, 28, subtype);
    object::seal_checksum(b);
}
