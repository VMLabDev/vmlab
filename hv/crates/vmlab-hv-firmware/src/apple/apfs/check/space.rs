//! The checker's part for the space manager, its free queues, the reaper
//! and the allocation bitmap against the blocks in use (AW2, AW9; card
//! MC12b2). The rules are the facts S1 to S18 of
//! [`super::super::spaceman::FACTS`], read in apfsprogs (MQ13); each rule
//! names its facts.

use std::cmp::Ordering;

use super::super::btree::{self, BTREE_ALLOW_GHOSTS, BTREE_EPHEMERAL};
use super::super::container::{self, Container};
use super::super::object::Storage;
use super::super::spaceman::{
    self as sm, Blocks, CAB_HEADER_LEN, CHUNK_INFO_LEN, CIB_HEADER_LEN, FQ_KEY_LEN, FQ_VAL_LEN,
    IP_BM_COPIES, NR_BHM_FLAG, NR_CONTINUE, NR_FLAGS_VALID_MASK, OBJECT_TYPE_SPACEMAN_CAB,
    OBJECT_TYPE_SPACEMAN_CIB, OBJECT_TYPE_SPACEMAN_FREE_QUEUE, REAPER_LEN, Reaper, SD_MAIN,
    SD_TIER2, SFQ_IP, SFQ_MAIN, SFQ_TIER2, SM_FLAG_VERSIONED, SM_FLAGS_VALID_MASK,
    SPACEMAN_IP_BM_BLOCK_COUNT_MAX, SPACEMAN_IP_BM_INDEX_INVALID, SPACEMAN_IP_BM_TX_MULTIPLIER,
    STRUCT_LEN_VERSIONED, Spaceman,
};
use super::super::{u16_at, u32_at, u64_at};
use super::{Checker, TreeSpec, rules};

/// How many blocks of one kind of mismatch a report names.
const NAMED: usize = 8;

/// What the allocation check needs of the space manager: each chunk of the
/// main device, its first block, its blocks and its bitmap's block.
pub(super) struct Space {
    chunks: Vec<(u64, u64, u64)>,
}

/// The order of a free queue's keys: transaction, then address (page 162).
fn fq_key_order(a: &[u8], b: &[u8]) -> Ordering {
    (u64_at(a, 0), u64_at(a, 8)).cmp(&(u64_at(b, 0), u64_at(b, 8)))
}

impl Checker<'_, '_> {
    /// Check the space manager in `bytes`; what the allocation check needs
    /// when its chunks could be walked.
    pub(super) fn spaceman(&mut self, bytes: &[u8]) -> Option<Space> {
        let c = self.c;
        let bs = c.block_size;
        let s = match Spaceman::read(bytes) {
            Ok(s) => s,
            Err(e) => {
                self.refuse(&rules::SPACEMAN, e);
                return None;
            }
        };
        if s.flags & !SM_FLAGS_VALID_MASK != 0
            || (s.flags & SM_FLAG_VERSIONED != 0 && s.struct_size as usize != STRUCT_LEN_VERSIONED)
        {
            self.refuse(
                &rules::SPACEMAN_FLAGS,
                format!("sm_flags {:#x}, sm_struct_size {}", s.flags, s.struct_size),
            );
        }
        if s.block_size != bs
            || u64::from(s.blocks_per_chunk) != sm::blocks_per_chunk(bs)
            || s.chunks_per_cib != sm::chunks_per_cib(bs)
            || s.cibs_per_cab != sm::cibs_per_cab(bs)
        {
            self.refuse(
                &rules::SPACEMAN_GEOMETRY,
                format!(
                    "sm_block_size {}, sm_blocks_per_chunk {}, sm_chunks_per_cib {}, sm_cibs_per_cab {} for blocks of {bs} bytes",
                    s.block_size, s.blocks_per_chunk, s.chunks_per_cib, s.cibs_per_cab
                ),
            );
            return None;
        }
        if c.sb.incompatible_features & container::NX_INCOMPAT_FUSION != 0 {
            self.partial.push(
                "the container is a Fusion container, whose space manager is not checked".into(),
            );
            return None;
        }

        // The devices (S3, O35).
        let main = s.dev[SD_MAIN];
        let (chunks, cibs, cabs) = sm::device_counts(bs, c.sb.block_count);
        if main.block_count != c.sb.block_count
            || main.chunk_count != chunks
            || u64::from(main.cib_count) != cibs
            || u64::from(main.cab_count) != cabs
            || main.reserved != 0
            || main.reserved2 != 0
        {
            self.refuse(
                &rules::SPACEMAN_DEVICE,
                format!(
                    "the main device: {} blocks, {} chunks, {} CIBs, {} CABs; the container of {} blocks asks {chunks}, {cibs} and {cabs}",
                    main.block_count, main.chunk_count, main.cib_count, main.cab_count, c.sb.block_count
                ),
            );
            return None;
        }
        let t2 = s.dev[SD_TIER2];
        if t2
            != (sm::Device {
                addr_offset: t2.addr_offset,
                ..Default::default()
            })
        {
            self.refuse(
                &rules::SPACEMAN_DEVICE,
                format!("the tier-2 device of a container without Fusion: {t2:?}"),
            );
        }

        // The internal pool (S9 to S13).
        let ip_ok = self.internal_pool(&s, bytes, chunks + cibs + cabs);
        let mut ip_used = Blocks::new();
        let in_ip = |addr: u64| addr >= s.ip_base && addr - s.ip_base < s.ip_block_count;

        // The chunk-info blocks, through the CIB address blocks when there
        // are any (S4, S5, S6, S7).
        let entries = if cabs > 0 { cabs } else { cibs };
        if !self.offset_ok(&s, bytes, main.addr_offset, 8 * entries as usize, 8) {
            return None;
        }
        let top: Vec<u64> = (0..entries as usize)
            .map(|i| u64_at(bytes, main.addr_offset as usize + 8 * i))
            .collect();
        let mut cib_addrs: Vec<(u64, u64)> = Vec::new(); // (address, the newest transaction its CAB allows)
        if cabs > 0 {
            for (i, &addr) in top.iter().enumerate() {
                let what = format!("CIB address block {i}");
                let (b, xid) = self.part(&what, addr, OBJECT_TYPE_SPACEMAN_CAB, &s)?;
                if in_ip(addr) {
                    ip_used.add(addr - s.ip_base, 1);
                } else {
                    self.used.add(addr, 1);
                }
                let per = u64::from(s.cibs_per_cab);
                let want = per.min(cibs - per * i as u64);
                let count = u64::from(u32_at(&b, 36));
                if u64::from(u32_at(&b, 32)) != i as u64 || count != want {
                    self.refuse(
                        &rules::CHUNK_INFO_BLOCK,
                        format!(
                            "{what}: index {}, {count} CIBs, not {i} and {want}",
                            u32_at(&b, 32)
                        ),
                    );
                    return None;
                }
                for j in 0..count as usize {
                    cib_addrs.push((u64_at(&b, CAB_HEADER_LEN + 8 * j), xid));
                }
            }
        } else {
            cib_addrs = top.iter().map(|a| (*a, s.header.xid)).collect();
        }
        let bpc = sm::blocks_per_chunk(bs);
        let per_cib = u64::from(s.chunks_per_cib);
        let mut out = Vec::with_capacity(chunks as usize);
        let mut free_sum = 0u64;
        let mut cab_newest: Option<(u64, u64)> = None; // (cab xid, newest cib xid) of the current CAB
        let mut bad_free = 0usize;
        for (i, &(addr, above)) in cib_addrs.iter().enumerate() {
            let what = format!("chunk-info block {i}");
            let (b, xid) = self.part(&what, addr, OBJECT_TYPE_SPACEMAN_CIB, &s)?;
            if in_ip(addr) {
                ip_used.add(addr - s.ip_base, 1);
            } else {
                self.used.add(addr, 1);
            }
            if xid > above {
                self.refuse(
                    &rules::CHUNK_INFO_BLOCK,
                    format!("{what}: transaction {xid} above its CIB address block's {above}"),
                );
            }
            if cabs > 0 {
                let per = s.cibs_per_cab as usize;
                if i % per == 0 {
                    self.cab_newest(cab_newest.take());
                }
                let e = cab_newest.get_or_insert((above, 0));
                e.1 = e.1.max(xid);
            }
            let want = per_cib.min(chunks - per_cib * i as u64);
            let count = u64::from(u32_at(&b, 36));
            if u64::from(u32_at(&b, 32)) != i as u64 || count != want {
                self.refuse(
                    &rules::CHUNK_INFO_BLOCK,
                    format!(
                        "{what}: index {}, {count} chunks, not {i} and {want}",
                        u32_at(&b, 32)
                    ),
                );
                return None;
            }
            let mut newest = 0u64;
            for j in 0..count as usize {
                let at = CIB_HEADER_LEN + CHUNK_INFO_LEN * j;
                let chunk = per_cib * i as u64 + j as u64;
                let first = chunk * bpc;
                let blocks = bpc.min(c.sb.block_count - first);
                let (ci_xid, ci_addr) = (u64_at(&b, at), u64_at(&b, at + 8));
                let (ci_blocks, ci_free) = (
                    u64::from(u32_at(&b, at + 16)),
                    u64::from(u32_at(&b, at + 20)),
                );
                let bitmap = u64_at(&b, at + 24);
                newest = newest.max(ci_xid);
                if ci_addr != first
                    || ci_blocks != blocks
                    || ci_xid == 0
                    || ci_xid > xid
                    || (bitmap != 0 && !in_ip(bitmap))
                {
                    self.refuse(
                        &rules::CHUNK_INFO,
                        format!(
                            "chunk {chunk}: at block {ci_addr} with {ci_blocks} blocks, transaction {ci_xid}, bitmap at {bitmap}; asked block {first} with {blocks} blocks"
                        ),
                    );
                    return None;
                }
                let free = if bitmap == 0 {
                    blocks
                } else {
                    ip_used.add(bitmap - s.ip_base, 1);
                    match c.block(bitmap) {
                        Ok(bits) => blocks.saturating_sub(sm::ones(&bits)),
                        Err(e) => {
                            self.refuse(&rules::CHUNK_INFO, format!("chunk {chunk}: {e}"));
                            return None;
                        }
                    }
                };
                if ci_free != free {
                    bad_free += 1;
                    if bad_free <= NAMED {
                        self.refuse(
                            &rules::FREE_COUNT,
                            format!(
                                "chunk {chunk}: ci_free_count {ci_free}, its bitmap has {free} free"
                            ),
                        );
                    }
                }
                free_sum += ci_free;
                out.push((first, blocks, bitmap));
            }
            if newest != xid {
                self.refuse(
                    &rules::CHUNK_INFO_BLOCK,
                    format!("{what}: transaction {xid}, its newest chunk {newest}"),
                );
            }
        }
        self.cab_newest(cab_newest);
        if main.free_count != free_sum {
            self.refuse(
                &rules::FREE_COUNT,
                format!(
                    "sm_free_count {}, the chunks have {free_sum}",
                    main.free_count
                ),
            );
        }

        // The free queues (S15, S16).
        for (q, limit) in [
            (SFQ_IP, sm::ip_fq_node_limit(chunks)),
            (SFQ_MAIN, sm::main_fq_node_limit(c.sb.block_count)),
        ] {
            self.free_queue(&s, q, limit, &mut ip_used);
        }
        let t2q = s.fq[SFQ_TIER2];
        if t2q != sm::FreeQueue::default() {
            self.refuse(
                &rules::FREE_QUEUE,
                format!("the tier-2 queue of a container without Fusion: {t2q:?}"),
            );
        }

        // The internal pool's current bitmap against what lies in it (S12).
        if let Some(bits) = ip_ok {
            let len = s.ip_bm_size_in_blocks as usize * bs as usize;
            let want = ip_used
                .bitmap(0, s.ip_block_count, len)
                .unwrap_or_else(|| vec![0; len]);
            if bits != want {
                let at = bits
                    .iter()
                    .zip(&want)
                    .position(|(a, b)| a != b)
                    .unwrap_or(0);
                self.refuse(
                    &rules::INTERNAL_POOL,
                    format!(
                        "the internal pool's bitmap differs from its chunk bitmaps, CIBs, CABs and free queue from block {} of the pool",
                        at * 8
                    ),
                );
            }
        }
        Some(Space { chunks: out })
    }

    /// The newest transaction of a CAB's CIBs is the CAB's (S5).
    fn cab_newest(&mut self, cab: Option<(u64, u64)>) {
        if let Some((xid, newest)) = cab
            && xid != newest
        {
            self.refuse(
                &rules::CHUNK_INFO_BLOCK,
                format!("a CIB address block of transaction {xid} whose newest CIB is {newest}"),
            );
        }
    }

    /// A chunk-info or CIB address block at `addr`: its bytes and its
    /// transaction, when its header holds (S5).
    fn part(&mut self, what: &str, addr: u64, kind: u32, s: &Spaceman) -> Option<(Vec<u8>, u64)> {
        let Ok(b) = self.c.block(addr) else {
            self.refuse(
                &rules::CHUNK_INFO_BLOCK,
                format!("{what} at block {addr} cannot be read"),
            );
            return None;
        };
        let h = self.object(what, addr, &b, kind, Storage::Physical)?;
        if h.kind() != kind || h.subtype != 0 || h.xid > s.header.xid {
            self.refuse(
                &rules::CHUNK_INFO_BLOCK,
                format!(
                    "{what} at block {addr}: type {:#x}, subtype {:#x}, transaction {} under a space manager of {}",
                    h.kind(),
                    h.subtype,
                    h.xid,
                    s.header.xid
                ),
            );
            return None;
        }
        Some((b, h.xid))
    }

    /// An array of `len` bytes at `offset` of the space manager (S4, S14).
    fn offset_ok(
        &mut self,
        s: &Spaceman,
        bytes: &[u8],
        offset: u32,
        len: usize,
        align: usize,
    ) -> bool {
        let at = offset as usize;
        if at < s.struct_len() || !at.is_multiple_of(align) || at.saturating_add(len) > bytes.len()
        {
            self.refuse(
                &rules::SPACEMAN_OFFSETS,
                format!(
                    "an array of {len} bytes at {offset} of a space manager of {} bytes whose structure is {}",
                    bytes.len(),
                    s.struct_len()
                ),
            );
            return false;
        }
        true
    }

    /// The internal pool and its ring (S9 to S11, S13); the current
    /// bitmap when it could be read.
    fn internal_pool(&mut self, s: &Spaceman, bytes: &[u8], parts: u64) -> Option<Vec<u8>> {
        let c = self.c;
        let bs = c.block_size;
        let size = u64::from(s.ip_bm_size_in_blocks);
        let ring = u64::from(s.ip_bm_block_count);
        let sizes_ok = s.ip_block_count == 3 * parts
            && size == s.ip_block_count.div_ceil(sm::blocks_per_chunk(bs))
            && ring == u64::from(IP_BM_COPIES) * size
            && s.ip_bm_block_count <= SPACEMAN_IP_BM_BLOCK_COUNT_MAX
            && s.ip_bm_tx_multiplier == SPACEMAN_IP_BM_TX_MULTIPLIER
            && s.ip_base
                .checked_add(s.ip_block_count)
                .is_some_and(|e| e <= c.sb.block_count)
            && s.ip_bm_base
                .checked_add(ring)
                .is_some_and(|e| e <= c.sb.block_count);
        if !sizes_ok {
            self.refuse(
                &rules::INTERNAL_POOL,
                format!(
                    "{} blocks at {} with a bitmap of {size} blocks in a ring of {ring} at {}, multiplier {}; the devices ask {} blocks",
                    s.ip_block_count, s.ip_base, s.ip_bm_base, s.ip_bm_tx_multiplier, 3 * parts
                ),
            );
            return None;
        }
        self.used.add(s.ip_bm_base, ring);
        self.used.add(s.ip_base, s.ip_block_count);
        if !self.offset_ok(s, bytes, s.ip_bm_free_next_offset, 2 * ring as usize, 2)
            || !self.offset_ok(s, bytes, s.ip_bitmap_offset, 2 * size as usize, 2)
            || !self.offset_ok(s, bytes, s.ip_bm_xid_offset, 8 * size as usize, 8)
        {
            return None;
        }
        let next = |i: u64| u16_at(bytes, s.ip_bm_free_next_offset as usize + 2 * i as usize);
        // The free list from the head to the tail (S11).
        let (head, tail) = (u64::from(s.ip_bm_free_head), u64::from(s.ip_bm_free_tail));
        let mut free = vec![false; ring as usize];
        let mut at = head;
        let mut sound = head < ring && tail < ring;
        while sound {
            if free[at as usize] {
                sound = false;
                break;
            }
            free[at as usize] = true;
            if at == tail {
                break;
            }
            let n = next(at);
            if u64::from(n) >= ring {
                sound = false;
                break;
            }
            at = u64::from(n);
        }
        let free_count = free.iter().filter(|f| **f).count() as u64;
        if !sound
            || next(tail) != SPACEMAN_IP_BM_INDEX_INVALID
            || free_count + size != ring
            || (0..ring).any(|i| !free[i as usize] && next(i) != SPACEMAN_IP_BM_INDEX_INVALID)
        {
            self.refuse(
                &rules::INTERNAL_POOL,
                format!(
                    "the ring's free list from {head} to {tail} is not a list of {} blocks",
                    ring - size
                ),
            );
            return None;
        }
        let mut bits = Vec::with_capacity(size as usize * bs as usize);
        let mut seen = Vec::new();
        for i in 0..size {
            let off = u64::from(u16_at(bytes, s.ip_bitmap_offset as usize + 2 * i as usize));
            let xid = u64_at(bytes, s.ip_bm_xid_offset as usize + 8 * i as usize);
            if off >= ring || free[off as usize] || seen.contains(&off) || xid > c.sb.header.xid {
                self.refuse(
                    &rules::INTERNAL_POOL,
                    format!("bitmap block {i}: ring block {off}, transaction {xid}"),
                );
                return None;
            }
            seen.push(off);
            match c.block(s.ip_bm_base + off) {
                Ok(b) => bits.extend(b),
                Err(e) => {
                    self.refuse(&rules::INTERNAL_POOL, format!("bitmap block {i}: {e}"));
                    return None;
                }
            }
        }
        Some(bits)
    }

    /// Free queue `q` of the space manager (S15, S16): its blocks are in
    /// use, in the internal pool for the pool's queue.
    fn free_queue(&mut self, s: &Spaceman, q: usize, limit: u16, ip_used: &mut Blocks) {
        let c = self.c;
        let fq = s.fq[q];
        let what = format!("free queue {q}");
        if fq.pad16 != 0 || fq.pad32 != 0 || fq.reserved != 0 || fq.node_limit != limit {
            self.refuse(
                &rules::FREE_QUEUE,
                format!(
                    "{what}: node limit {}, asked {limit}; padding {}, {}, {}",
                    fq.node_limit, fq.pad16, fq.pad32, fq.reserved
                ),
            );
        }
        let root = match c.tree_root(fq.tree_oid, Storage::Ephemeral, None) {
            Ok(r) => r,
            Err(e) => {
                self.refuse(&rules::FREE_QUEUE, format!("{what}: {e}"));
                return;
            }
        };
        let info = btree::Node::parse(root.1.clone()).ok().and_then(|n| n.info);
        let Some(info) = info else {
            self.refuse(
                &rules::FREE_QUEUE,
                format!("{what}: its root has no information"),
            );
            return;
        };
        if info.flags & BTREE_EPHEMERAL == 0
            || info.flags & BTREE_ALLOW_GHOSTS == 0
            || info.key_size != FQ_KEY_LEN
            || info.val_size != FQ_VAL_LEN
            || info.node_count > u64::from(fq.node_limit)
        {
            self.refuse(
                &rules::FREE_QUEUE,
                format!(
                    "{what}: tree flags {:#x}, key size {}, value size {}, {} nodes under a limit of {}",
                    info.flags, info.key_size, info.val_size, info.node_count, fq.node_limit
                ),
            );
        }
        let load = c.loader(Storage::Ephemeral, None, Container::node_size(&root.1));
        let spec = TreeSpec {
            what: what.clone(),
            subtype: Some(OBJECT_TYPE_SPACEMAN_FREE_QUEUE),
            key_size: None,
            val_size: None,
            order: Some(fq_key_order),
            strict: true,
            hash: None,
            load: &*load,
        };
        let Some(leaves) = self.tree(&spec, root.0, root.1) else {
            return;
        };
        let (mut count, mut oldest) = (0u64, 0u64);
        for e in leaves {
            let (xid, paddr) = (u64_at(&e.key, 0), u64_at(&e.key, 8));
            let len = e.value.as_ref().map_or(1, |v| u64_at(v, 0));
            let ip = paddr >= s.ip_base && paddr - s.ip_base < s.ip_block_count;
            let ip_end = paddr.saturating_add(len) <= s.ip_base + s.ip_block_count;
            if len == 0 || xid > c.sb.header.xid || (q == SFQ_IP) != ip || (ip && !ip_end) {
                self.refuse(
                    &rules::FREE_QUEUE,
                    format!("{what}: {len} blocks at {paddr}, transaction {xid}"),
                );
                continue;
            }
            count += len;
            if oldest == 0 || xid < oldest {
                oldest = xid;
            }
            if ip {
                ip_used.add(paddr - s.ip_base, len);
            } else {
                self.used.add(paddr, len);
            }
        }
        if fq.count != count || fq.oldest_xid != oldest {
            self.refuse(
                &rules::FREE_QUEUE,
                format!(
                    "{what}: sfq_count {} and sfq_oldest_xid {}, the tree has {count} blocks from {oldest}",
                    fq.count, fq.oldest_xid
                ),
            );
        }
    }

    /// The reaper (S17).
    pub(super) fn reaper(&mut self, bytes: &[u8]) {
        let bs = self.c.block_size;
        let r = match Reaper::read(bytes) {
            Ok(r) => r,
            Err(e) => {
                self.refuse(&rules::REAPER, e);
                return;
            }
        };
        let mut wrong: Vec<String> = Vec::new();
        if r.flags & !NR_FLAGS_VALID_MASK != 0 || r.flags & NR_BHM_FLAG == 0 {
            wrong.push(format!("nr_flags {:#x}", r.flags));
        }
        if r.state_buffer_size as usize != bs as usize - REAPER_LEN {
            wrong.push(format!("nr_state_buffer_size {}", r.state_buffer_size));
        }
        if r.head == 0 {
            let empty = r.completed_id == 0
                && r.tail == 0
                && r.rlcount == 0
                && r.kind == 0
                && r.size == 0
                && r.fs_oid == 0
                && r.oid == 0
                && r.xid == 0
                && r.nrle_flags == 0
                && r.next_reap_id != 0
                && r.flags & NR_CONTINUE == 0
                && bytes[REAPER_LEN.min(bytes.len())..].iter().all(|b| *b == 0);
            if !empty {
                wrong.push("a reaper with no list that is not empty".into());
            }
        } else {
            self.partial
                .push(format!("the reaper has a list at {}", r.head));
        }
        if !wrong.is_empty() {
            self.refuse(&rules::REAPER_STATE, wrong.join(", "));
        }
    }

    /// What of the container superblock names blocks the checker does not
    /// reach (O35).
    pub(super) fn unreached(&mut self) {
        let c = self.c;
        let at = c.sb.xp_desc_base + u64::from(c.sb_index);
        let Ok(b) = c.block(at) else {
            return;
        };
        for (name, from, to) in [
            ("nx_blocked_out_prange", 1240, 1256),
            ("nx_evict_mapping_tree_oid", 1256, 1264),
            ("nx_keylocker", 1296, 1312),
            ("nx_fusion_mt_oid and nx_fusion_wbc", 1352, 1384),
            ("nx_mkb_locker", 1392, 1408),
        ] {
            if b[from..to].iter().any(|x| *x != 0) {
                self.partial.push(format!("{name} is set"));
            }
        }
    }

    /// The bitmap against the blocks in use (S8, O35).
    pub(super) fn allocation(&mut self, space: &Space) {
        let c = self.c;
        let bs = c.block_size as usize;
        let strict = self.partial.is_empty() && self.report.violations.is_empty();
        if let Some(&(s, n)) = self.used.ranges().last()
            && s + n > c.sb.block_count
        {
            self.refuse(
                &rules::ALLOCATION_BITMAP,
                format!("block {} is in use past the container's end", s + n - 1),
            );
        }
        let (mut unmarked, mut unused) = (Vec::new(), Vec::new());
        for &(first, blocks, bitmap) in &space.chunks {
            let want = self.used.bitmap(first, blocks, bs);
            let have = if bitmap == 0 {
                None
            } else {
                c.block(bitmap).ok()
            };
            let zero = vec![0u8; bs];
            let (w, h) = (
                want.as_deref().unwrap_or(&zero),
                have.as_deref().unwrap_or(&zero),
            );
            if w == h {
                continue;
            }
            for (i, (a, b)) in w.iter().zip(h).enumerate() {
                for bit in 0..8 {
                    let block = first + 8 * i as u64 + bit;
                    let (x, y) = (a >> bit & 1, b >> bit & 1);
                    if x == 1 && y == 0 && unmarked.len() < NAMED {
                        unmarked.push(block);
                    }
                    if x == 0 && y == 1 && unused.len() < NAMED {
                        unused.push(block);
                    }
                }
            }
        }
        if !unmarked.is_empty() {
            self.refuse(
                &rules::ALLOCATION_BITMAP,
                format!("blocks in use and marked free: {unmarked:?}"),
            );
        }
        if !unused.is_empty() {
            if strict {
                self.refuse(
                    &rules::ALLOCATION_BITMAP,
                    format!("blocks marked in use that nothing uses: {unused:?}"),
                );
            } else {
                self.note(format!(
                    "blocks marked in use that the checker did not find a user of, not judged ({}): {unused:?}",
                    if self.partial.is_empty() {
                        "the container breaks other rules".to_string()
                    } else {
                        self.partial.join("; ")
                    }
                ));
            }
        }
    }
}
