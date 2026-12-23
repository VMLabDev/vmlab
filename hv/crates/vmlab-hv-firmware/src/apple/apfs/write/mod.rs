//! The writer of an APFS container, part 1 (phase macos-m1, card MC12b1:
//! AW1, AW3, AW4 and AW5 of the addition of MC10,
//! `hv/docs/plans/phase-macos-m1/DESIGN.md`).
//!
//! Source: T6, Apple's published "Apple File System Reference" of
//! 2020-06-22, the same as the reader's (see [`super`]). A statement below
//! names its page. No open implementation was read for this part. Where
//! the reference gives a field and no rule, the writer writes the value
//! named in its doc and the place is a line of [`super::OPEN`] (MU20).
//!
//! The parts:
//!
//! - this module: the container (AW1 without the GPT, AW3): the
//!   superblock with its copy at block zero, one checkpoint in its two
//!   areas, the checkpoint-mapping block, the object maps of the container
//!   and of each volume, every object with its checksum.
//! - [`btree`]: the B-tree writer (AW4).
//! - [`volume`]: the volume superblock, roles, the volume group of a system
//!   and a data volume, the feature flags, and the file-system tree of an
//!   empty volume (AW5); and a volume's snapshot (AW8; card MC12c-w3),
//!   from the facts N1 to N8 of [`super::snapshot::FACTS`] (MQ13).
//! - [`gpt`]: the GUID partition table around the container (AW1), and
//!   its reader.
//!
//! - [`files`]: the inodes of directories and files, their directory
//!   entries with the name hash, the sibling links of hard links and the
//!   directory stats (AW6 part 1, card MC12c-w1); the data streams of files
//!   and extended attributes, embedded or in streams (AW6 part 2, card
//!   MC12c-w2), which [`volume`] places with their file extents and the
//!   extent-reference tree.
//! - [`spaceman`]: the space manager, its free queues and the reaper
//!   (AW2, AW9; card MC12b2), from the facts S1 to S18 of
//!   [`super::spaceman::FACTS`] (MQ13).
//! - [`content`]: the content of the composed disk (AW11; cards MC12d-w
//!   and MC12d-w2): the data volume with the folders the system volume
//!   links to, the agent with its launch description, an empty VM volume,
//!   the Preboot volume with the boot objects given at build time, and the
//!   choices of [`content::FIRST_BOOT`].
//! - [`inplace`]: a volume of the user's container kept at the same block
//!   addresses byte for byte, with this writer's space manager and object
//!   map around it (AW7's writer part, card MC12c-w4; O52, O53).
//! - [`reseal`]: the user's system volume made again, sealed and with a
//!   snapshot, its file data where the source has it (card MC12d, #2787).
//! - [`disk`]: the disk composer of B6b (MN20; card MC12c-c), one call
//!   from the user's container, the firmlinks, the boot objects and the
//!   agent to the whole disk: the GPT, the container around the system
//!   volume in place, the data, Preboot and VM volumes.
//!
//! A sealed volume ([`volume::Seal`], card MC12d): the hashed file-system
//! tree without headers, the file extent tree, the file data hashes and the
//! integrity metadata (pages 150 to 158).
//!
//! What the writer does not write: a clone, a sparse file,
//! encryption (AW10: every volume has APFS_FS_UNENCRYPTED). The file
//! extents a caller puts in a volume's records name blocks the caller
//! fills; the writer places nothing there and marks them in use. The data
//! of the files it is given goes into blocks it gives out, as every object.
//!
//! The layout, every object at transaction [`XID`]:
//!
//! | Block | What |
//! |---|---|
//! | 0 | the copy of the superblock |
//! | 1, then [`desc_blocks`] | the checkpoint descriptor area: the mapping block, then the superblock |
//! | then [`data_blocks`] | the checkpoint data area: the space manager, the reaper, the internal pool's and the main device's free queues (S18, S19, O36) |
//! | then | the internal pool's bitmap ring and the internal pool ([`spaceman::Plan`]) |
//! | then, per volume | the data of its files and attribute streams; its file-system tree; with a snapshot, the snapshot's extent-reference tree and the object map's snapshot tree; its object map's tree, its object map, its extent-reference tree; with a snapshot, the snapshot's superblock; its snapshot metadata tree, its superblock |
//! | then | the container's object map's tree, then the object map |
//!
//! A block that a caller's file extent names is skipped by the placement,
//! and the two checkpoint areas and the ring with the internal pool move
//! past the extents that lie where they would go.
//! Everything else reads as zeros: the writer's [`Image`] holds the
//! written blocks only.

pub mod added;
pub mod btree;
pub mod content;
pub mod decmpfs_fuzzing;
pub mod disk;
pub mod files;
pub mod gpt;
pub mod inplace;
pub mod reseal;
pub mod spaceman;
pub mod volume;

#[cfg(test)]
mod content_tests;
#[cfg(test)]
mod data_tests;
#[cfg(test)]
mod decmpfs_fuzzing_tests;
#[cfg(test)]
mod disk_tests;
#[cfg(test)]
mod files_tests;
#[cfg(test)]
mod inplace_tests;
#[cfg(test)]
mod seal_tests;
#[cfg(test)]
mod snap_tests;
#[cfg(test)]
mod space_tests;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use super::Source;
use super::check::{fail, rules};
use super::container::{
    CHECKPOINT_MAP_LAST, MAPPING_LEN, MAPPINGS_AT, NX_CRYPTO_SW, NX_FLAGS_AT, NX_INCOMPAT_VERSION2,
    NX_MAGIC, NX_MAX_FILE_SYSTEMS, NX_MAXIMUM_BLOCK_SIZE, NX_MINIMUM_BLOCK_SIZE,
    NX_MINIMUM_CONTAINER_SIZE, OMAP_MANUALLY_MANAGED,
};
use super::object::{
    self, OBJ_EPHEMERAL, OBJ_PHYSICAL, OBJECT_TYPE_BTREE, OBJECT_TYPE_CHECKPOINT_MAP,
    OBJECT_TYPE_NX_REAPER, OBJECT_TYPE_NX_SUPERBLOCK, OBJECT_TYPE_OMAP, OBJECT_TYPE_OMAP_SNAPSHOT,
    OBJECT_TYPE_SPACEMAN, OID_NX_SUPERBLOCK, OID_RESERVED_COUNT, Storage,
};
use super::snapshot::{OMAP_SNAPSHOT_KEY_LEN, OMAP_SNAPSHOT_LEN};
use super::spaceman::{Blocks, OBJECT_TYPE_SPACEMAN_FREE_QUEUE, main_fq_node_limit};
use super::volume::CRYPTO_SW_ID;

pub use volume::VolumeSpec;

/// The transaction of every object the writer makes: the first one, since
/// zero is not a valid transaction (page 12).
pub const XID: u64 = 1;
/// The blocks of the checkpoint descriptor area of a container of
/// `blocks`. Page 30 gives the field and no size (O25); the sizes are S19.
pub fn desc_blocks(blocks: u64) -> u32 {
    const GIB: u64 = 1 << 18;
    match blocks {
        n if n < GIB / 2 => 8,
        n if n < GIB => 12,
        n if n < 50 * GIB => 20 + (60 * ((n - GIB) / (GIB / 2)) / 23) as u32,
        _ => 280,
    }
}

/// The blocks of the checkpoint data area of a container of `blocks` whose
/// first checkpoint has `eph_blocks` of ephemeral objects: S19, and never
/// less than four such checkpoints (O36).
///
/// The area bounds the ephemeral objects of the container as long as it is
/// used, and the main device's free queue grows with what a transaction
/// frees. An area of eight blocks holds two checkpoints with one node of
/// that queue each: macOS 13.5 mounts such a container, and then syncs and
/// writes fail with ENOSPC while blocks are free (card #2999, G221).
pub fn data_blocks(blocks: u64, eph_blocks: u32) -> u32 {
    const HALF_GIB: u64 = 1 << 17;
    let n = match blocks {
        n if n < 4_545 => 52,
        n if n < 13_633 => 124,
        n if n < 36_353 => 160 + 36 * ((n - 13_633) / 4_544),
        n if n < 131_777 => 308 + 4 * ((n - 36_353) / 4_544),
        n if n < 2 * HALF_GIB => 648 + 4 * ((n - 131_777) / 4_544),
        n if n == 2 * HALF_GIB => 992,
        n if n < 8 * HALF_GIB => {
            // The last term is below zero at the start of some steps.
            let halves = (n - 2 * HALF_GIB) / HALF_GIB;
            let rest = (n as i64 - 261_280 - halves as i64 * 131_776) / 2_272;
            (1_248 + 488 * halves).saturating_add_signed(4 * rest)
        }
        n if n < 31 * HALF_GIB => 4_112 + 256 * ((n - 8 * HALF_GIB) / HALF_GIB),
        n if n < 100 * HALF_GIB => 10_000 + 256 * ((n - 31 * HALF_GIB) / HALF_GIB),
        _ => 27_672,
    };
    (n as u32).max(4 * eph_blocks)
}
/// `NX_EPH_MIN_BLOCK_COUNT`, `NX_MAX_FILE_SYSTEM_EPH_STRUCTS` and
/// `NX_EPH_INFO_VERSION_1` (page 34).
pub const NX_EPH_MIN_BLOCK_COUNT: u64 = 8;
pub const NX_MAX_FILE_SYSTEM_EPH_STRUCTS: u64 = 4;
pub const NX_EPH_INFO_VERSION_1: u64 = 1;

/// What the container is.
#[derive(Clone, Debug)]
pub struct ContainerSpec {
    pub block_size: u32,
    pub block_count: u64,
    /// `nx_uuid`.
    pub uuid: [u8; 16],
    /// The volumes, in the order of `nx_fs_oid`.
    pub volumes: Vec<VolumeSpec>,
    /// The time of every timestamp the writer sets, in nanoseconds since
    /// 1970 (page 89), so that the same inputs give the same container.
    pub time: u64,
    /// NX_CRYPTO_SW (page 37): the container uses software cryptography,
    /// the kind of storage with no hardware encryption (page 135). Every
    /// file extent the writer makes then has the crypto identifier
    /// CRYPTO_SW_ID (page 37), and every data stream names it as its
    /// default (page 107). A container with no volume never has the flag
    /// (page 37), so the writer sets it only when it writes a volume.
    pub crypto_sw: bool,
}

/// A container or a disk as the writer makes it: the blocks it wrote, and
/// zeros elsewhere.
#[derive(Clone, Debug, Default)]
pub struct Image {
    pub size: u64,
    /// Byte offset to bytes. The pieces do not overlap.
    pub pieces: BTreeMap<u64, Vec<u8>>,
}

impl Image {
    pub fn new(size: u64) -> Image {
        Image {
            size,
            pieces: BTreeMap::new(),
        }
    }

    /// Put `bytes` at `offset`, in place of a piece of the same place.
    pub fn put(&mut self, offset: u64, bytes: Vec<u8>) {
        self.pieces.insert(offset, bytes);
    }

    /// The piece at `offset`, for a test that breaks one.
    pub fn piece_mut(&mut self, offset: u64) -> Option<&mut Vec<u8>> {
        self.pieces.get_mut(&offset)
    }

    /// Write the image into `file`, which becomes `size` bytes long.
    pub fn write_to(&self, file: &std::fs::File) -> Result<(), String> {
        file.set_len(self.size)
            .map_err(|e| format!("sizing the image: {e}"))?;
        self.write_pieces(file, 0)
    }

    /// Write the pieces of the image into `file`, `base` bytes in.
    pub fn write_pieces(&self, file: &std::fs::File, base: u64) -> Result<(), String> {
        use std::os::unix::fs::FileExt;
        for (offset, bytes) in &self.pieces {
            file.write_all_at(bytes, base + *offset)
                .map_err(|e| format!("writing {} bytes at {offset}: {e}", bytes.len()))?;
        }
        Ok(())
    }
}

impl Source for Image {
    fn size(&self) -> u64 {
        self.size
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), String> {
        let end = offset
            .checked_add(buf.len() as u64)
            .filter(|end| *end <= self.size)
            .ok_or_else(|| format!("a read past the end of the image at {offset}"))?;
        buf.fill(0);
        let first = self
            .pieces
            .range(..offset)
            .next_back()
            .map(|(at, _)| *at)
            .unwrap_or(offset);
        for (at, bytes) in self.pieces.range(first..end) {
            let piece_end = at + bytes.len() as u64;
            if piece_end <= offset {
                continue;
            }
            let from = offset.max(*at);
            let to = end.min(piece_end);
            buf[(from - offset) as usize..(to - offset) as usize]
                .copy_from_slice(&bytes[(from - at) as usize..(to - at) as usize]);
        }
        Ok(())
    }
}

pub(crate) fn put16(b: &mut [u8], at: usize, v: u16) {
    b[at..at + 2].copy_from_slice(&v.to_le_bytes());
}

pub(crate) fn put32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

pub(crate) fn put64(b: &mut [u8], at: usize, v: u64) {
    b[at..at + 8].copy_from_slice(&v.to_le_bytes());
}

/// An object header (page 10), without its checksum.
pub(crate) fn header(b: &mut [u8], oid: u64, type_and_flags: u32, subtype: u32) {
    header_at(b, oid, type_and_flags, subtype, XID);
}

/// An object header of transaction `xid`.
pub(crate) fn header_at(b: &mut [u8], oid: u64, type_and_flags: u32, subtype: u32, xid: u64) {
    put64(b, 8, oid);
    put64(b, 16, xid);
    put32(b, 24, type_and_flags);
    put32(b, 28, subtype);
}

/// The running state of a write: the next free block after the
/// checkpoint areas and the next identifier (page 13).
pub(crate) struct Alloc {
    pub block_size: u32,
    pub block_count: u64,
    pub next_block: u64,
    pub next_oid: u64,
    pub image: Image,
    /// The blocks the callers' file extents name, which no object takes.
    pub reserved: Blocks,
    /// The blocks given out, and how many.
    pub used: Blocks,
    pub allocated: u64,
    /// The crypto identifier of every file extent and data stream the
    /// writer makes: CRYPTO_SW_ID in a container of software cryptography
    /// ([`ContainerSpec::crypto_sw`]), else zero.
    pub crypto_id: u64,
}

impl Alloc {
    pub fn block(&mut self) -> Result<u64, String> {
        let next = self.next_block;
        let ranges = self.reserved.ranges();
        let at = ranges.partition_point(|(s, n)| s + n <= next);
        let b = match ranges.get(at) {
            Some(&(s, n)) if s <= next => s + n,
            _ => next,
        };
        if b >= self.block_count {
            return Err(fail(
                &rules::CONTAINER_SIZE,
                format!(
                    "the container of {} blocks is full: the writer needs more",
                    self.block_count
                ),
            ));
        }
        self.next_block = b + 1;
        self.used.add(b, 1);
        self.allocated += 1;
        Ok(b)
    }

    pub fn oid(&mut self) -> u64 {
        let o = self.next_oid;
        self.next_oid += 1;
        o
    }

    pub fn put_block(&mut self, addr: u64, bytes: Vec<u8>) {
        self.image.put(addr * u64::from(self.block_size), bytes);
    }

    pub fn zeroed(&self) -> Vec<u8> {
        vec![0; self.block_size as usize]
    }

    /// Write a tree whose nodes are physical: each its own block.
    pub fn physical_tree(
        &mut self,
        subtype: u32,
        fixed: Option<(usize, usize)>,
        records: &[(Vec<u8>, Vec<u8>)],
    ) -> Result<btree::Tree, String> {
        let spec = btree::TreeSpec {
            node_size: self.block_size as usize,
            storage: Storage::Physical,
            subtype,
            fixed,
            xid: XID,
            hashed: None,
        };
        let tree = btree::write(&spec, records, &mut || {
            let b = self.block()?;
            Ok((b, b))
        })?;
        for n in &tree.nodes {
            self.put_block(n.addr, n.bytes.clone());
        }
        Ok(tree)
    }

    /// Write an object map (pages 44 to 47) of `maps`, (identifier,
    /// transaction, block) entries, each one block: its tree, then the
    /// object. Its block. `snapshots`, the transactions of a volume's
    /// snapshots, gives it a snapshot tree before its tree (N4). A volume
    /// kept in place keeps its transaction ([`inplace`]).
    pub fn omap_at(
        &mut self,
        maps: &[(u64, u64, u64)],
        flags: u32,
        snapshots: &[u64],
    ) -> Result<u64, String> {
        let maps: Vec<(u64, u64, u64, u32)> =
            maps.iter().map(|(o, x, p)| (*o, *x, *p, 0)).collect();
        self.omap_of(&maps, flags, snapshots)
    }

    /// [`Alloc::omap_at`] of (identifier, transaction, block, `ov_flags`)
    /// entries: a node without a header has OMAP_VAL_NOHEADER (page 47).
    pub fn omap_of(
        &mut self,
        maps: &[(u64, u64, u64, u32)],
        flags: u32,
        snapshots: &[u64],
    ) -> Result<u64, String> {
        let snap_tree = if snapshots.is_empty() {
            None
        } else {
            let mut xids = snapshots.to_vec();
            xids.sort();
            let records: Vec<(Vec<u8>, Vec<u8>)> = xids
                .iter()
                .map(|x| (x.to_le_bytes().to_vec(), vec![0; OMAP_SNAPSHOT_LEN]))
                .collect();
            let tree = self.physical_tree(
                OBJECT_TYPE_OMAP_SNAPSHOT,
                Some((OMAP_SNAPSHOT_KEY_LEN, OMAP_SNAPSHOT_LEN)),
                &records,
            )?;
            Some((tree.root_oid, xids.len() as u32, xids[xids.len() - 1]))
        };
        let mut maps = maps.to_vec();
        maps.sort();
        let records: Vec<(Vec<u8>, Vec<u8>)> = maps
            .iter()
            .map(|(oid, xid, paddr, ov_flags)| {
                let mut k = vec![0; 16];
                put64(&mut k, 0, *oid);
                put64(&mut k, 8, *xid);
                let mut v = vec![0; 16];
                put32(&mut v, 0, *ov_flags);
                put32(&mut v, 4, self.block_size);
                put64(&mut v, 8, *paddr);
                (k, v)
            })
            .collect();
        let tree = self.physical_tree(OBJECT_TYPE_OMAP, Some((16, 16)), &records)?;
        let addr = self.block()?;
        let mut b = self.zeroed();
        header(&mut b, addr, OBJ_PHYSICAL | OBJECT_TYPE_OMAP, 0);
        put32(&mut b, 32, flags);
        put32(&mut b, 40, OBJ_PHYSICAL | OBJECT_TYPE_BTREE);
        put32(&mut b, 44, OBJ_PHYSICAL | OBJECT_TYPE_BTREE);
        put64(&mut b, 48, tree.root_oid);
        if let Some((root, count, newest)) = snap_tree {
            put32(&mut b, 36, count);
            put64(&mut b, 56, root);
            put64(&mut b, 64, newest);
        }
        object::seal_checksum(&mut b);
        self.put_block(addr, b);
        Ok(addr)
    }
}

/// `nx_max_file_systems` for a container of `size` bytes: one volume for
/// each 512 MiB, rounded up, at most `NX_MAX_FILE_SYSTEMS` (page 32).
pub fn max_file_systems(size: u128) -> u32 {
    size.div_ceil(512 << 20).min(NX_MAX_FILE_SYSTEMS as u128) as u32
}

/// Write the container of `spec`.
pub fn write(spec: &ContainerSpec) -> Result<Image, String> {
    write_around(spec, None)
}

/// Write the container of `spec` around `kept`, a volume whose blocks stay
/// where the source has them ([`inplace`]). Without one this is [`write`].
pub(crate) fn write_around(
    spec: &ContainerSpec,
    kept: Option<&inplace::InPlace>,
) -> Result<Image, String> {
    let bs = spec.block_size;
    if !(NX_MINIMUM_BLOCK_SIZE..=NX_MAXIMUM_BLOCK_SIZE).contains(&bs) || !bs.is_power_of_two() {
        return Err(fail(&rules::BLOCK_SIZE, format!("a block of {bs} bytes")));
    }
    let size = u128::from(spec.block_count) * u128::from(bs);
    if size < u128::from(NX_MINIMUM_CONTAINER_SIZE) {
        return Err(fail(
            &rules::CONTAINER_SIZE,
            format!("a container of {size} bytes"),
        ));
    }
    let max_fs = max_file_systems(size);
    let count = spec.volumes.len() + usize::from(kept.is_some());
    if count > max_fs as usize {
        return Err(fail(
            &rules::NX_MAX_FILE_SYSTEMS,
            format!("{count} volumes in a container of {size} bytes, which holds {max_fs}"),
        ));
    }
    if let Some(k) = kept {
        k.fits(bs, spec.block_count, max_fs)?;
    }
    // NX_CRYPTO_SW (page 37): never on a container with no volume, and
    // not around a kept volume, whose file extents are the source's.
    if spec.crypto_sw && kept.is_some() {
        return Err(fail(
            &rules::NX_CRYPTO_SW,
            "software cryptography around a kept volume, whose file extents the writer does not make".to_string(),
        ));
    }
    let crypto_sw = spec.crypto_sw && count > 0;
    volume::check_groups(
        &spec.volumes,
        kept.and_then(|k| k.group.map(|g| (k.role, g))),
    )?;
    // The index of each volume in nx_fs_oid: the kept volume keeps its own,
    // which its superblock names (apfs_fs_index), and the others take the
    // rest in order.
    let indices: Vec<usize> = (0..)
        .filter(|i| kept.is_none_or(|k| k.index != *i))
        .take(spec.volumes.len())
        .collect();

    let mut kept_blocks = kept.map(|k| k.blocks.clone()).unwrap_or_default();
    if let Some(k) = kept {
        k.outside_zero()?;
    }
    // The blocks the callers' file extents name: inside the container and
    // not a kept block. An extent at block zero is a hole.
    let mut reserved = Blocks::new();
    for v in &spec.volumes {
        for (first, count) in volume::file_extents(v.records.as_deref().unwrap_or(&[]), bs)? {
            if let Some(k) = kept {
                k.outside_extent(&mut kept_blocks, &v.name, first, count)?;
            }
            if first.saturating_add(count) > spec.block_count {
                return Err(fail(
                    &rules::FILE_EXTENT,
                    format!(
                        "volume {}: an extent of {count} blocks at block {first}, past the container's {} blocks",
                        v.name, spec.block_count
                    ),
                ));
            }
            reserved.add(first, count);
        }
    }
    for &(first, count) in kept_blocks.ranges() {
        reserved.add(first, count);
    }
    // The two checkpoint areas from block 1, then the ring and the internal
    // pool, each past the kept blocks (AW7) and the callers' file extents
    // that lie there: the data of a volume the composer makes again stays
    // where the user's image has it (MC12d). The superblock names both
    // areas by their first block (page 30). The data area holds the space
    // manager, the reaper and the two free queue roots (S18).
    let probe = spaceman::Plan::new(bs, spec.block_count, 0)?;
    let eph_blocks = probe.spaceman_blocks() + 3;
    let desc_blocks = desc_blocks(spec.block_count);
    let data_blocks = data_blocks(spec.block_count, eph_blocks);
    let desc_base = inplace::place(&mut reserved, 1, u64::from(desc_blocks));
    let data_base = inplace::place(
        &mut reserved,
        desc_base + u64::from(desc_blocks),
        u64::from(data_blocks),
    );
    let data_end = data_base + u64::from(data_blocks);
    let plan = inplace::place_plan(bs, spec.block_count, data_end, &mut reserved.clone())?;
    let mut a = Alloc {
        block_size: bs,
        block_count: spec.block_count,
        next_block: plan.end(),
        // The kept volume's identifiers stay below the source's
        // nx_next_oid; the writer's start there.
        next_oid: kept.map_or(OID_RESERVED_COUNT, |k| k.next_oid.max(OID_RESERVED_COUNT)),
        image: Image::new(spec.block_count * u64::from(bs)),
        reserved: reserved.clone(),
        used: Blocks::new(),
        crypto_id: if crypto_sw { CRYPTO_SW_ID } else { 0 },
        allocated: 0,
    };

    // The volumes, and the container's object map that finds them.
    let mut fs_oids = vec![0u64; max_fs as usize];
    let mut nx_maps = Vec::new();
    for (v, &index) in spec.volumes.iter().zip(&indices) {
        let (oid, addr) = volume::write(&mut a, v, index as u32, spec.time)?;
        fs_oids[index] = oid;
        nx_maps.push((oid, XID, addr));
    }
    if let Some(k) = kept {
        fs_oids[k.index] = k.oid;
        nx_maps.push((k.oid, k.omap_xid, k.addr));
    }
    let omap_addr = a.omap_at(&nx_maps, OMAP_MANUALLY_MANAGED, &[])?;
    // The checkpoint's transaction: [`XID`], or the source's checkpoint's
    // when a volume is kept, so that the reader finds the kept volume's
    // virtual objects as of it (page 44, O52).
    let cp_xid = kept.map_or(XID, |k| k.xid.max(XID));

    // The checkpoint: its ephemeral objects in the data area, its mapping
    // block and superblock in the descriptor area (pages 26, 30 and 40).
    let spaceman_oid = a.oid();
    let reaper_oid = a.oid();
    let ip_fq_oid = a.oid();
    let main_fq_oid = a.oid();
    let spaceman_addr = data_base;
    let reaper_addr = spaceman_addr + u64::from(plan.spaceman_blocks());
    let ip_fq_addr = reaper_addr + 1;
    let main_fq_addr = reaper_addr + 2;

    // Every block in use (S8): block zero, the two checkpoint areas whole,
    // what the placement gave out and the file extents; the space manager
    // adds its ring and its internal pool.
    let mut used = a.used.clone();
    used.add(0, 1);
    used.add(desc_base, u64::from(desc_blocks));
    used.add(data_base, u64::from(data_blocks));
    for &(s, n) in reserved.ranges() {
        used.add(s, n);
    }
    let sm = spaceman::write(
        &plan,
        &mut used,
        &spaceman::Objects {
            spaceman: spaceman_oid,
            ip_free_queue: ip_fq_oid,
            main_free_queue: main_fq_oid,
            xid: cp_xid,
        },
    )?;
    for (addr, bytes) in sm.blocks {
        a.put_block(addr, bytes);
    }
    a.image
        .put(spaceman_addr * u64::from(bs), sm.spaceman.clone());
    a.put_block(reaper_addr, spaceman::reaper(bs, reaper_oid, cp_xid));
    a.put_block(ip_fq_addr, sm.ip_free_queue);
    a.put_block(main_fq_addr, sm.main_free_queue);

    let map_addr = desc_base;
    let mut map = a.zeroed();
    header_at(
        &mut map,
        map_addr,
        OBJ_PHYSICAL | OBJECT_TYPE_CHECKPOINT_MAP,
        0,
        cp_xid,
    );
    put32(&mut map, 32, CHECKPOINT_MAP_LAST);
    let mappings = [
        (
            OBJECT_TYPE_SPACEMAN,
            0,
            sm.spaceman.len() as u32,
            spaceman_oid,
            spaceman_addr,
        ),
        (OBJECT_TYPE_NX_REAPER, 0, bs, reaper_oid, reaper_addr),
        (
            OBJECT_TYPE_BTREE,
            OBJECT_TYPE_SPACEMAN_FREE_QUEUE,
            bs,
            ip_fq_oid,
            ip_fq_addr,
        ),
        (
            OBJECT_TYPE_BTREE,
            OBJECT_TYPE_SPACEMAN_FREE_QUEUE,
            bs,
            main_fq_oid,
            main_fq_addr,
        ),
    ];
    put32(&mut map, 36, mappings.len() as u32);
    for (i, (kind, subtype, size, oid, paddr)) in mappings.into_iter().enumerate() {
        let at = MAPPINGS_AT + MAPPING_LEN * i;
        put32(&mut map, at, OBJ_EPHEMERAL | kind);
        put32(&mut map, at + 4, subtype);
        put32(&mut map, at + 8, size);
        put64(&mut map, at + 24, oid);
        put64(&mut map, at + 32, paddr);
    }
    object::seal_checksum(&mut map);
    a.put_block(map_addr, map);

    let mut sb = a.zeroed();
    header_at(
        &mut sb,
        OID_NX_SUPERBLOCK,
        OBJ_EPHEMERAL | OBJECT_TYPE_NX_SUPERBLOCK,
        0,
        cp_xid,
    );
    put32(&mut sb, 32, NX_MAGIC);
    put32(&mut sb, 36, bs);
    put64(&mut sb, 40, spec.block_count);
    put64(&mut sb, 64, NX_INCOMPAT_VERSION2);
    if crypto_sw {
        put64(&mut sb, NX_FLAGS_AT, NX_CRYPTO_SW);
    }
    sb[72..88].copy_from_slice(&spec.uuid);
    put64(&mut sb, 88, a.next_oid);
    put64(&mut sb, 96, cp_xid + 1);
    put32(&mut sb, 104, desc_blocks);
    put32(&mut sb, 108, data_blocks);
    put64(&mut sb, 112, desc_base);
    put64(&mut sb, 120, data_base);
    // This checkpoint is the descriptor area's blocks 0 and 1 and the data
    // area's first `eph_blocks`; the next one starts after them (page 31).
    put32(&mut sb, 128, 2);
    put32(&mut sb, 132, eph_blocks % data_blocks);
    put32(&mut sb, 136, 0);
    put32(&mut sb, 140, 2);
    put32(&mut sb, 144, 0);
    put32(&mut sb, 148, eph_blocks);
    put64(&mut sb, 152, spaceman_oid);
    put64(&mut sb, 160, omap_addr);
    put64(&mut sb, 168, reaper_oid);
    put32(&mut sb, 180, max_fs);
    for (i, oid) in fs_oids.iter().enumerate() {
        put64(&mut sb, 184 + 8 * i, *oid);
    }
    // The minimum block count is the main free queue's node limit in a
    // container of 128 MiB or less (page 34).
    let min_blocks = if size > 128 << 20 {
        NX_EPH_MIN_BLOCK_COUNT
    } else {
        u64::from(main_fq_node_limit(spec.block_count))
    };
    put64(
        &mut sb,
        1312,
        (min_blocks << 32) | (NX_MAX_FILE_SYSTEM_EPH_STRUCTS << 16) | NX_EPH_INFO_VERSION_1,
    );
    object::seal_checksum(&mut sb);
    a.put_block(desc_base + 1, sb.clone());
    a.put_block(0, sb);
    Ok(a.image)
}
