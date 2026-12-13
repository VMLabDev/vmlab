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
//!   empty volume (AW5).
//! - [`gpt`]: the GUID partition table around the container (AW1), and
//!   its reader.
//!
//! What this part does not write. The space manager and the reaper are
//! MC12b2 (AW2, AW9). Here each is a **placeholder**: an ephemeral object
//! of the checkpoint with its header alone, plus `sm_block_size` and the
//! main free queue's `sfq_tree_node_limit` in the space manager, which
//! `nx_ephemeral_info` repeats (page 34). The checker of MC12a accepts it,
//! because it checks those headers only (O2, O3); it is not the smallest
//! form the reference allows, which the reference does not state, and
//! Apple's driver is expected to refuse it (MU20). No file content (MC12c,
//! MC12d), no sealed volume, no encryption (AW10: every volume has
//! APFS_FS_UNENCRYPTED).
//!
//! The layout, every object at transaction [`XID`]:
//!
//! | Block | What |
//! |---|---|
//! | 0 | the copy of the superblock |
//! | 1 to [`DESC_BLOCKS`] | the checkpoint descriptor area: the mapping block, then the superblock |
//! | then [`DATA_BLOCKS`] blocks | the checkpoint data area: the space manager, then the reaper |
//! | then, per volume | its file-system tree, its object map's tree, its object map, its extent-reference tree, its snapshot metadata tree, its superblock |
//! | then | the container's object map's tree, then the object map |
//!
//! Everything else reads as zeros: the writer's [`Image`] holds the
//! written blocks only.

pub mod btree;
pub mod gpt;
pub mod volume;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use super::Source;
use super::check::{fail, rules};
use super::container::{
    CHECKPOINT_MAP_LAST, MAPPING_LEN, MAPPINGS_AT, NX_INCOMPAT_VERSION2, NX_MAGIC,
    NX_MAX_FILE_SYSTEMS, NX_MAXIMUM_BLOCK_SIZE, NX_MINIMUM_BLOCK_SIZE, NX_MINIMUM_CONTAINER_SIZE,
    OMAP_MANUALLY_MANAGED,
};
use super::object::{
    self, OBJ_EPHEMERAL, OBJ_PHYSICAL, OBJECT_TYPE_BTREE, OBJECT_TYPE_CHECKPOINT_MAP,
    OBJECT_TYPE_NX_REAPER, OBJECT_TYPE_NX_SUPERBLOCK, OBJECT_TYPE_OMAP, OBJECT_TYPE_SPACEMAN,
    OID_NX_SUPERBLOCK, OID_RESERVED_COUNT, Storage,
};

pub use volume::VolumeSpec;

/// The transaction of every object the writer makes: the first one, since
/// zero is not a valid transaction (page 12).
pub const XID: u64 = 1;
/// The sizes of the two checkpoint areas. Page 30 gives the fields and no
/// size (O25).
pub const DESC_BLOCKS: u32 = 8;
pub const DATA_BLOCKS: u32 = 8;
/// `NX_EPH_MIN_BLOCK_COUNT`, `NX_MAX_FILE_SYSTEM_EPH_STRUCTS` and
/// `NX_EPH_INFO_VERSION_1` (page 34).
pub const NX_EPH_MIN_BLOCK_COUNT: u64 = 8;
pub const NX_MAX_FILE_SYSTEM_EPH_STRUCTS: u64 = 4;
pub const NX_EPH_INFO_VERSION_1: u64 = 1;
/// Where the space manager keeps `sm_fq[SFQ_MAIN].sfq_tree_node_limit`:
/// `sm_fq` at 200, 40 bytes a queue, the limit at 24 in a queue (pages 159
/// to 161).
pub const SPACEMAN_MAIN_FQ_NODE_LIMIT_AT: usize = 200 + 40 + 24;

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
        use std::os::unix::fs::FileExt;
        file.set_len(self.size)
            .map_err(|e| format!("sizing the image: {e}"))?;
        for (offset, bytes) in &self.pieces {
            file.write_all_at(bytes, *offset)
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
    put64(b, 8, oid);
    put64(b, 16, XID);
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
}

impl Alloc {
    pub fn block(&mut self) -> Result<u64, String> {
        let b = self.next_block;
        if b >= self.block_count {
            return Err(fail(
                &rules::CONTAINER_SIZE,
                format!(
                    "the container of {} blocks is full: the writer needs more",
                    self.block_count
                ),
            ));
        }
        self.next_block += 1;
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
    /// block) at [`XID`], each one block: its tree, then the object. Its
    /// block.
    pub fn omap(&mut self, maps: &[(u64, u64)], flags: u32) -> Result<u64, String> {
        let mut maps = maps.to_vec();
        maps.sort();
        let records: Vec<(Vec<u8>, Vec<u8>)> = maps
            .iter()
            .map(|(oid, paddr)| {
                let mut k = vec![0; 16];
                put64(&mut k, 0, *oid);
                put64(&mut k, 8, XID);
                let mut v = vec![0; 16];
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
    if spec.volumes.len() > max_fs as usize {
        return Err(fail(
            &rules::NX_MAX_FILE_SYSTEMS,
            format!(
                "{} volumes in a container of {size} bytes, which holds {max_fs}",
                spec.volumes.len()
            ),
        ));
    }
    volume::check_groups(&spec.volumes)?;

    let desc_base = 1u64;
    let data_base = desc_base + u64::from(DESC_BLOCKS);
    let mut a = Alloc {
        block_size: bs,
        block_count: spec.block_count,
        next_block: data_base + u64::from(DATA_BLOCKS),
        next_oid: OID_RESERVED_COUNT,
        image: Image::new(spec.block_count * u64::from(bs)),
    };

    // The volumes, and the container's object map that finds them.
    let mut fs_oids = Vec::new();
    let mut nx_maps = Vec::new();
    for (index, v) in spec.volumes.iter().enumerate() {
        let (oid, addr) = volume::write(&mut a, v, index as u32, spec.time)?;
        fs_oids.push(oid);
        nx_maps.push((oid, addr));
    }
    let omap_addr = a.omap(&nx_maps, OMAP_MANUALLY_MANAGED)?;

    // The checkpoint: its ephemeral objects in the data area, its mapping
    // block and superblock in the descriptor area (pages 26, 30 and 40).
    let spaceman_oid = a.oid();
    let reaper_oid = a.oid();
    let spaceman_addr = data_base;
    let reaper_addr = data_base + 1;
    let mut sm = a.zeroed();
    header(
        &mut sm,
        spaceman_oid,
        OBJ_EPHEMERAL | OBJECT_TYPE_SPACEMAN,
        0,
    );
    put32(&mut sm, 32, bs);
    put16(
        &mut sm,
        SPACEMAN_MAIN_FQ_NODE_LIMIT_AT,
        NX_EPH_MIN_BLOCK_COUNT as u16,
    );
    object::seal_checksum(&mut sm);
    a.put_block(spaceman_addr, sm);
    let mut reaper = a.zeroed();
    header(
        &mut reaper,
        reaper_oid,
        OBJ_EPHEMERAL | OBJECT_TYPE_NX_REAPER,
        0,
    );
    object::seal_checksum(&mut reaper);
    a.put_block(reaper_addr, reaper);

    let map_addr = desc_base;
    let mut map = a.zeroed();
    header(
        &mut map,
        map_addr,
        OBJ_PHYSICAL | OBJECT_TYPE_CHECKPOINT_MAP,
        0,
    );
    put32(&mut map, 32, CHECKPOINT_MAP_LAST);
    let mappings = [
        (OBJECT_TYPE_SPACEMAN, spaceman_oid, spaceman_addr),
        (OBJECT_TYPE_NX_REAPER, reaper_oid, reaper_addr),
    ];
    put32(&mut map, 36, mappings.len() as u32);
    for (i, (kind, oid, paddr)) in mappings.into_iter().enumerate() {
        let at = MAPPINGS_AT + MAPPING_LEN * i;
        put32(&mut map, at, OBJ_EPHEMERAL | kind);
        put32(&mut map, at + 8, bs);
        put64(&mut map, at + 24, oid);
        put64(&mut map, at + 32, paddr);
    }
    object::seal_checksum(&mut map);
    a.put_block(map_addr, map);

    let mut sb = a.zeroed();
    header(
        &mut sb,
        OID_NX_SUPERBLOCK,
        OBJ_EPHEMERAL | OBJECT_TYPE_NX_SUPERBLOCK,
        0,
    );
    put32(&mut sb, 32, NX_MAGIC);
    put32(&mut sb, 36, bs);
    put64(&mut sb, 40, spec.block_count);
    put64(&mut sb, 64, NX_INCOMPAT_VERSION2);
    sb[72..88].copy_from_slice(&spec.uuid);
    put64(&mut sb, 88, a.next_oid);
    put64(&mut sb, 96, XID + 1);
    put32(&mut sb, 104, DESC_BLOCKS);
    put32(&mut sb, 108, DATA_BLOCKS);
    put64(&mut sb, 112, desc_base);
    put64(&mut sb, 120, data_base);
    // This checkpoint is the descriptor area's blocks 0 and 1 and the data
    // area's blocks 0 and 1; the next one starts after them (page 31).
    put32(&mut sb, 128, 2);
    put32(&mut sb, 132, 2);
    put32(&mut sb, 136, 0);
    put32(&mut sb, 140, 2);
    put32(&mut sb, 144, 0);
    put32(&mut sb, 148, 2);
    put64(&mut sb, 152, spaceman_oid);
    put64(&mut sb, 160, omap_addr);
    put64(&mut sb, 168, reaper_oid);
    put32(&mut sb, 180, max_fs);
    for (i, oid) in fs_oids.iter().enumerate() {
        put64(&mut sb, 184 + 8 * i, *oid);
    }
    put64(
        &mut sb,
        1312,
        (NX_EPH_MIN_BLOCK_COUNT << 32)
            | (NX_MAX_FILE_SYSTEM_EPH_STRUCTS << 16)
            | NX_EPH_INFO_VERSION_1,
    );
    object::seal_checksum(&mut sb);
    a.put_block(desc_base + 1, sb.clone());
    a.put_block(0, sb);
    Ok(a.image)
}
