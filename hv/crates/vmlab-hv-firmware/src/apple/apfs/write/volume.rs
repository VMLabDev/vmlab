//! The volume superblock and what a volume needs around it (AW5; the
//! reference, pages 51 to 70): its object map, its file-system tree, its
//! extent-reference and snapshot metadata trees, its role, its volume
//! group and its feature flags.
//!
//! - The file-system tree is virtual (`apfs_root_tree_type`, page 53),
//!   each node mapped by the volume's object map. The extent-reference and
//!   snapshot metadata trees are physical (O41): a root leaf, with no
//!   record but a snapshot's two (page 53).
//! - A volume with a snapshot ([`VolumeSpec::snapshot`], AW8) has it in
//!   transaction [`XID`]: its metadata and name records (pages 117 to 119),
//!   a physical copy of the superblock, the extent-reference tree the
//!   volume had, and a record in the object map's snapshot tree, from the
//!   facts N1 to N8 of [`super::super::snapshot::FACTS`] (O44).
//! - A stream of [`files::layout`] takes blocks of the allocator, so the
//!   space manager marks them in use, before the trees; its data goes there
//!   and its file extents (page 104) name them, in order from logical
//!   address zero, each at most the stream's `extent_blocks` and inside one
//!   physically contiguous run.
//! - The extent-reference tree (page 103) has one physical extent for each
//!   physically contiguous run of one stream's file extents, of kind
//!   APFS_KIND_NEW, owned by the stream and referenced once
//!   (linux-apfs-rw `apfs_insert_new_phys_extent`), whether the extents are
//!   the writer's or a caller's ([`extent_refs`]); two streams that share a
//!   block are refused, the writer making no clone. Its keys are not of
//!   fixed size (apfsck `parse_subtree`). A caller may give the records
//!   instead ([`VolumeSpec::extentref`]). With a snapshot the records are in
//!   the snapshot's tree and the volume's is empty (O51).
//! - A volume group (page 59) is one system volume and one data volume
//!   with the same `apfs_volume_group_id`, both with
//!   APFS_FEATURE_VOLGRP_SYSTEM_INO_SPACE set.
//! - Every volume is written without encryption: APFS_FS_UNENCRYPTED
//!   (page 61, AW10).
//! - A volume whose records the caller does not give holds the two inodes
//!   page 96 names: the root directory and the private directory, both
//!   directories whose parent is ROOT_DIR_PARENT, named `root` and
//!   `private-dir` by entries in ROOT_DIR_PARENT (O28), or the tree of
//!   directories and empty files the caller gives ([`super::files`], AW6
//!   part 1), with the data of its files and their extended attributes
//!   (part 2).
//! - Its directory entry keys are hashed when it is case-insensitive or
//!   normalization-insensitive, and plain otherwise (O4); every key the
//!   caller gives must have that form, and the records are ordered by it.
//! - A sealed volume ([`VolumeSpec::seal`], [`Seal`]; pages 150 to 158,
//!   card MC12d, #2787) has APFS_INCOMPAT_SEALED_VOLUME and four things an
//!   unsealed one has not. Where the reference gives a layout and no rule
//!   the writer does what the sealed volumes of the user's restore image
//!   do, measured on helios in counts, sizes and offsets (MC12d of
//!   `MC6-REPORT.md`):
//!   - **The file-system tree is hashed and has no headers**
//!     ([`btree::Hashed`]). Its nodes are virtual, each mapped by the
//!     object map with OMAP_VAL_NOHEADER (page 47).
//!   - **The file extents are in the file extent tree** (pages 154, 155),
//!     a physical tree of fixed sizes, 16 and 16 bytes, and not in the
//!     file-system tree: the records of type APFS_TYPE_FILE_EXTENT that a
//!     caller gives or [`place`] makes move there. With a snapshot there
//!     are two such trees of the same records, one the volume's and one
//!     the snapshot's (O54).
//!   - **The file data hashes** (pages 156, 157; O9, answered by MC12d):
//!     one record of type APFS_TYPE_FILE_INFO for each
//!     [`HASH_CHUNK_BLOCKS`] blocks of a stream's logical range from zero,
//!     the last one shorter, its key the logical byte offset, its value the
//!     count of blocks hashed and the hash over those whole blocks, the
//!     bytes past the stream's size in the last block included. The writer
//!     makes them for the streams it places; for a caller's file extents
//!     the caller gives them ([`file_info`]), since only the caller has
//!     the data.
//!   - **The integrity metadata** (pages 150, 151): a virtual object of
//!     version 2 whose root hash, at byte 128, is the hash of the root
//!     node (O8).

use std::cmp::Ordering;
use std::collections::HashMap;

use super::super::check::{fail, rules};
use super::super::container::OMAP_VAL_NOHEADER;
use super::super::object::{
    self, OBJ_PHYSICAL, OBJECT_TYPE_BLOCKREFTREE, OBJECT_TYPE_BTREE, OBJECT_TYPE_FEXT_TREE,
    OBJECT_TYPE_FS, OBJECT_TYPE_FSTREE, OBJECT_TYPE_INTEGRITY_META, OBJECT_TYPE_SNAPMETATREE,
    Storage,
};
use super::super::snapshot::{NUM_SNAPSHOTS_AT, SNAP_META_VAL_LEN, SNAP_NAME_MAX, SNAP_NAME_OID};
use super::super::volume::{
    APFS_FEATURE_VOLGRP_SYSTEM_INO_SPACE, APFS_FS_UNENCRYPTED, APFS_INCOMPAT_CASE_INSENSITIVE,
    APFS_INCOMPAT_NORMALIZATION_INSENSITIVE, APFS_INCOMPAT_SEALED_VOLUME, APFS_MAGIC,
    APFS_TYPE_DIR_REC, APFS_TYPE_FILE_EXTENT, APFS_TYPE_FILE_INFO, APFS_TYPE_INODE,
    APFS_TYPE_SIBLING_LINK, APFS_TYPE_SNAP_METADATA, APFS_TYPE_SNAP_NAME, APFS_TYPE_XATTR,
    APFS_VOL_ROLE_DATA, APFS_VOL_ROLE_SYSTEM, APFS_VOLUME_ENUM_SHIFT, HashType, INODE_VAL_LEN,
    J_FILE_EXTENT_LEN_MASK, MIN_DOC_ID, MIN_USER_INO_NUM, OBJ_ID_MASK, OBJ_TYPE_SHIFT, S_IFDIR,
    S_IFLNK, S_IFMT, S_IFREG, drec_name,
};
use super::super::volume::{APFS_KIND_NEW, APFS_TYPE_EXTENT, PEXT_KIND_SHIFT, PEXT_LEN_MASK};
use super::files::{self, FileSpec, Naming};
use super::{Alloc, XID, btree, header, put16, put32, put64};

/// The size of `apfs_volname` (page 62), its null character included.
pub const APFS_VOLNAME_LEN: usize = 256;
/// The name the writer puts in `apfs_formatted_by.id` (page 66).
pub const FORMATTED_BY: &str = "vmlab apfs writer";

/// The blocks one file data hash covers at most (page 157 gives the
/// field, `hashed_len`, and no rule; O9): four, as every one of the
/// records of the sealed volumes of the user's restore image that is not
/// the last of its stream (MC12d, measured).
pub const HASH_CHUNK_BLOCKS: u64 = 4;
/// `APFS_FILE_INFO_DATA_HASH` (page 157), in the top byte of
/// `info_and_lba`.
pub const APFS_FILE_INFO_DATA_HASH: u64 = 1;
/// `INTEGRITY_META_VERSION_2` (page 151), the version of every sealed
/// volume of the user's restore image.
pub const INTEGRITY_META_VERSION: u32 = 2;
/// Where the root hash lies in the integrity metadata: after the fields
/// of `integrity_meta_phys_t` (page 150), `im_root_hash_offset`.
pub const ROOT_HASH_AT: usize = 128;
/// The offsets of `apfs_integrity_meta_oid`, `apfs_fext_tree_oid` and
/// `apfs_fext_tree_type` in the volume superblock (page 52).
pub const INTEGRITY_META_OID_AT: usize = 1024;
pub const FEXT_TREE_OID_AT: usize = 1032;
pub const FEXT_TREE_TYPE_AT: usize = 1040;

/// How a volume is sealed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seal {
    /// `im_hash_type` (page 152).
    pub hash: HashType,
}

impl Seal {
    /// SHA-256, the default of page 153 and the hash of every sealed
    /// volume of the user's restore image.
    pub fn sha256() -> Seal {
        Seal {
            hash: HashType::Sha256,
        }
    }
}

/// `im_hash_type` of `hash` (page 152).
pub fn hash_type_value(hash: HashType) -> u32 {
    match hash {
        HashType::Sha256 => 1,
        HashType::Sha512_256 => 2,
        HashType::Sha384 => 3,
        HashType::Sha512 => 4,
    }
}

/// One file data hash record (pages 156, 157): of the stream `id`, for
/// `blocks` blocks from the logical byte offset `logical`, whose hash over
/// those whole blocks is `digest`.
pub fn file_info(id: u64, logical: u64, blocks: u64, digest: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let mut k = jkey(id, APFS_TYPE_FILE_INFO);
    k.extend(((APFS_FILE_INFO_DATA_HASH << 56) | (logical & J_FILE_EXTENT_LEN_MASK)).to_le_bytes());
    let mut v = (blocks as u16).to_le_bytes().to_vec();
    v.push(digest.len() as u8);
    v.extend(digest);
    (k, v)
}

/// The file data hash records of a stream whose data the writer holds:
/// `data` from logical address zero, read as whole blocks of `bs` bytes
/// with zeros past its end.
pub fn file_infos(id: u64, data: &[u8], bs: u32, hash: HashType) -> files::Records {
    let chunk = (HASH_CHUNK_BLOCKS * u64::from(bs)) as usize;
    let mut out = Vec::new();
    for (i, piece) in data.chunks(chunk).enumerate() {
        let blocks = piece.len().div_ceil(bs as usize);
        let mut whole = piece.to_vec();
        whole.resize(blocks * bs as usize, 0);
        out.push(file_info(
            id,
            (i * chunk) as u64,
            blocks as u64,
            &hash.digest(&whole),
        ));
    }
    out
}

/// What a volume is.
#[derive(Clone, Debug)]
pub struct VolumeSpec {
    pub name: String,
    pub uuid: [u8; 16],
    /// `apfs_role` (page 63): one of the `APFS_VOL_ROLE_*` values.
    pub role: u16,
    /// APFS_INCOMPAT_CASE_INSENSITIVE (page 69).
    pub case_insensitive: bool,
    /// APFS_INCOMPAT_NORMALIZATION_INSENSITIVE (page 69); [`VolumeSpec::new`]
    /// sets it, as mkapfs does unless asked not to (MQ13).
    pub normalization_insensitive: bool,
    /// `apfs_volume_group_id`, for a member of a volume group (page 59).
    pub group: Option<[u8; 16]>,
    /// The records of the file-system tree, in any order; `None` for the
    /// records of [`VolumeSpec::files`].
    pub records: Option<Vec<(Vec<u8>, Vec<u8>)>>,
    /// The tree of directories and files the writer makes the records of
    /// ([`files::layout`]) when `records` is `None`; empty for an empty
    /// volume.
    pub files: Vec<FileSpec>,
    /// The records of the extent-reference tree, in any order; `None` for
    /// the records [`extent_refs`] derives from the file extents.
    pub extentref: Option<Vec<(Vec<u8>, Vec<u8>)>>,
    /// The name of a snapshot of the volume as written, taken in
    /// transaction [`XID`] (AW8, O44); `None` for a volume with no snapshot.
    pub snapshot: Option<String>,
    /// The seal (pages 150 to 158); `None` for an unsealed volume. With
    /// `records`, the caller gives the file data hashes of its file
    /// extents among them ([`file_info`]).
    pub seal: Option<Seal>,
    /// Flags of `apfs_features` (page 67) beside the group's
    /// APFS_FEATURE_VOLGRP_SYSTEM_INO_SPACE: those of a volume whose
    /// records the caller took from another volume.
    pub features: u64,
}

impl VolumeSpec {
    /// A volume of `role` with no records of its own.
    pub fn new(name: &str, role: u16, uuid: [u8; 16]) -> VolumeSpec {
        VolumeSpec {
            name: name.to_string(),
            uuid,
            role,
            case_insensitive: false,
            normalization_insensitive: true,
            group: None,
            records: None,
            files: Vec::new(),
            extentref: None,
            snapshot: None,
            seal: None,
            features: 0,
        }
    }

    /// How the volume names its files.
    pub fn naming(&self) -> Naming {
        Naming {
            case_insensitive: self.case_insensitive,
            hashed: self.case_insensitive || self.normalization_insensitive,
        }
    }
}

/// A role of the values page 63 defines: none, one of the flags below
/// `APFS_VOLUME_ENUM_SHIFT`, or one of the enumerated values above it.
pub fn role_defined(r: u16) -> bool {
    r == 0
        || (r < 1 << APFS_VOLUME_ENUM_SHIFT && r.is_power_of_two() && r <= 0x20)
        || (r & 0x3f == 0 && (1..=11).contains(&(r >> APFS_VOLUME_ENUM_SHIFT)))
}

/// Each volume group of the container is one system and one data volume
/// (page 59, AW5); each role is defined; each name fits.
/// `kept`, the role and group of a volume kept in place ([`super::inplace`]),
/// joins the groups of `volumes`.
pub fn check_groups(volumes: &[VolumeSpec], kept: Option<(u16, [u8; 16])>) -> Result<(), String> {
    let mut groups: HashMap<[u8; 16], Vec<u16>> = HashMap::new();
    if let Some((role, group)) = kept {
        groups.entry(group).or_default().push(role);
    }
    for v in volumes {
        if !role_defined(v.role) {
            return Err(fail(
                &rules::APFS_ROLE,
                format!("volume {}: role {:#x}", v.name, v.role),
            ));
        }
        if v.name.len() >= APFS_VOLNAME_LEN || v.name.contains('\0') {
            return Err(format!(
                "volume {:?}: a name of {} bytes, or with a null character, does not fit apfs_volname",
                v.name,
                v.name.len()
            ));
        }
        if let Some(name) = &v.snapshot
            && (name.is_empty() || name.len() >= SNAP_NAME_MAX || name.contains('\0'))
        {
            return Err(fail(
                &rules::SNAP_NAME,
                format!(
                    "volume {}: a snapshot name of {} bytes, empty, longer than {} or with a null character",
                    v.name,
                    name.len(),
                    SNAP_NAME_MAX - 1
                ),
            ));
        }
        if let Some(g) = v.group {
            if g == [0; 16] {
                return Err(fail(
                    &rules::VOLUME_GROUP,
                    format!("volume {}: a group of zeros", v.name),
                ));
            }
            groups.entry(g).or_default().push(v.role);
        }
    }
    for roles in groups.values() {
        let mut sorted = roles.clone();
        sorted.sort();
        if sorted != [APFS_VOL_ROLE_SYSTEM, APFS_VOL_ROLE_DATA] {
            return Err(fail(
                &rules::VOLUME_GROUP,
                format!(
                    "a volume group of the roles {roles:#x?}, not one system and one data volume"
                ),
            ));
        }
    }
    Ok(())
}

/// The key of a record: `obj_id_and_type` (page 72).
pub fn jkey(id: u64, kind: u8) -> Vec<u8> {
    ((id & OBJ_ID_MASK) | (u64::from(kind) << OBJ_TYPE_SHIFT))
        .to_le_bytes()
        .to_vec()
}

/// An inode record of a directory with no data stream and no extended
/// field (`j_inode_val_t`, page 74).
pub fn dir_inode(id: u64, parent: u64, mode: u16, nchildren: i32, time: u64) -> (Vec<u8>, Vec<u8>) {
    let mut v = vec![0u8; INODE_VAL_LEN];
    put64(&mut v, 0, parent);
    put64(&mut v, 8, id);
    for at in [16, 24, 32, 40] {
        put64(&mut v, at, time);
    }
    put32(&mut v, 56, nchildren as u32);
    put16(&mut v, 80, S_IFDIR | (mode & !S_IFMT));
    (jkey(id, APFS_TYPE_INODE), v)
}

/// The records of an empty volume: the root and the private directory
/// with their entries in ROOT_DIR_PARENT (page 96, O28), in the order of
/// [`record_order`].
pub fn empty_records(naming: Naming, time: u64) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut r = files::records(&[], naming, time).unwrap_or_default();
    r.sort_by(|x, y| record_order(naming.hashed, &x.0, &y.0));
    r
}

fn u16_le(b: &[u8], at: usize) -> u16 {
    b.get(at..at + 2)
        .map_or(0, |x| u16::from_le_bytes([x[0], x[1]]))
}

fn u32_le(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4)
        .map_or(0, |x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]))
}

fn u64_le(b: &[u8], at: usize) -> u64 {
    b.get(at..at + 8)
        .map_or(0, |x| u64::from_le_bytes(x.try_into().unwrap_or([0; 8])))
}

/// The writer's order of file-system record keys on a volume whose
/// directory entry keys are `hashed` or plain (O4, N4 of #2166): the form
/// is the volume's, never guessed from a key. Identifier, then type (page
/// 71); then for an extended attribute and a plain directory entry the
/// name (page 71), for a hashed directory entry the hash and then the name
/// (O27, as apfsck compares them), for a file extent its logical address
/// (O14), for a sibling link its sibling identifier as a number (apfsck
/// `read_sibling_link_key`), for a file data hash its logical address as
/// a number (card MC12d: as bytes, a hash at 64 KiB came before the one at
/// 16 KiB, and the checker refused the real image's volume), and for any other type the rest of the key's
/// bytes.
pub fn record_order(hashed: bool, a: &[u8], b: &[u8]) -> Ordering {
    let ka = u64_le(a, 0);
    let kb = u64_le(b, 0);
    let ida = (ka & OBJ_ID_MASK, (ka >> OBJ_TYPE_SHIFT) as u8);
    let idb = (kb & OBJ_ID_MASK, (kb >> OBJ_TYPE_SHIFT) as u8);
    ida.cmp(&idb).then_with(|| match ida.1 {
        APFS_TYPE_XATTR => a.get(10..).cmp(&b.get(10..)),
        APFS_TYPE_DIR_REC if hashed => {
            (u32_le(a, 8) >> 10, a.get(12..)).cmp(&(u32_le(b, 8) >> 10, b.get(12..)))
        }
        APFS_TYPE_DIR_REC => a.get(10..).cmp(&b.get(10..)),
        APFS_TYPE_FILE_EXTENT | APFS_TYPE_SIBLING_LINK | APFS_TYPE_FILE_INFO => {
            u64_le(a, 8).cmp(&u64_le(b, 8))
        }
        _ => a.get(8..).cmp(&b.get(8..)),
    })
}

/// The blocks the file extents of `records` name (page 104): each
/// `(first, count)`, a hole (block zero) left out. A length that is not
/// whole blocks is refused.
pub(crate) fn file_extents(
    records: &[(Vec<u8>, Vec<u8>)],
    block_size: u32,
) -> Result<Vec<(u64, u64)>, String> {
    let bs = u64::from(block_size);
    let mut out = Vec::new();
    for (k, v) in records {
        if k.len() < 16
            || v.len() < 16
            || u64_le(k, 0) >> OBJ_TYPE_SHIFT != u64::from(APFS_TYPE_FILE_EXTENT)
        {
            continue;
        }
        let len = u64_le(v, 0) & J_FILE_EXTENT_LEN_MASK;
        let phys = u64_le(v, 8);
        if !len.is_multiple_of(bs) {
            return Err(fail(
                &rules::FILE_EXTENT,
                format!("an extent of {len} bytes at block {phys}"),
            ));
        }
        if phys != 0 {
            out.push((phys, len / bs));
        }
    }
    Ok(out)
}

/// The file extents of `records` as `(first block, blocks, stream)`, a
/// hole left out; a length that is not whole blocks is refused.
fn extents_of(records: &[(Vec<u8>, Vec<u8>)], bs: u64) -> Result<Vec<(u64, u64, u64)>, String> {
    let mut out = Vec::new();
    for (k, v) in records {
        if k.len() < 16
            || v.len() < 16
            || u64_le(k, 0) >> OBJ_TYPE_SHIFT != u64::from(APFS_TYPE_FILE_EXTENT)
        {
            continue;
        }
        let len = u64_le(v, 0) & J_FILE_EXTENT_LEN_MASK;
        let phys = u64_le(v, 8);
        if !len.is_multiple_of(bs) {
            return Err(fail(
                &rules::FILE_EXTENT,
                format!("an extent of {len} bytes at block {phys}"),
            ));
        }
        if phys != 0 && len > 0 {
            out.push((phys, len / bs, u64_le(k, 0) & OBJ_ID_MASK));
        }
    }
    Ok(out)
}

/// The records of the extent-reference tree for the file extents of
/// `records` (page 103): one APFS_KIND_NEW extent of reference count 1 for
/// each physically contiguous run of one stream's extents, owned by that
/// stream (linux-apfs-rw `apfs_insert_new_phys_extent`), in key order. Two
/// extents that share a block are refused: the writer makes no clone.
pub fn extent_refs(
    records: &[(Vec<u8>, Vec<u8>)],
    block_size: u32,
) -> Result<files::Records, String> {
    let mut ext = extents_of(records, u64::from(block_size))?;
    ext.sort();
    let mut runs: Vec<(u64, u64, u64)> = Vec::new();
    for (first, count, owner) in ext {
        match runs.last_mut() {
            Some((s, n, _)) if first < *s + *n => {
                return Err(fail(
                    &rules::EXTENT_REFS,
                    format!("two file extents share block {first}: the writer makes no clone"),
                ));
            }
            Some((s, n, o)) if first == *s + *n && *o == owner => *n += count,
            _ => runs.push((first, count, owner)),
        }
    }
    Ok(runs
        .into_iter()
        .map(|(first, count, owner)| {
            let mut v = vec![0u8; super::super::volume::PHYS_EXT_VAL_LEN];
            put64(
                &mut v,
                0,
                (count & PEXT_LEN_MASK) | (u64::from(APFS_KIND_NEW) << PEXT_KIND_SHIFT),
            );
            put64(&mut v, 8, owner);
            put32(&mut v, 16, 1);
            (jkey(first, APFS_TYPE_EXTENT), v)
        })
        .collect())
}

/// Place `stream` in blocks of the allocator: its data in them, and its
/// file extents into `records`. Content from outside gets its blocks only.
fn place(
    a: &mut Alloc,
    stream: &files::Stream,
    records: &mut files::Records,
) -> Result<(), String> {
    let bs = u64::from(a.block_size);
    let blocks = stream.size().div_ceil(bs);
    // The physically contiguous runs.
    let mut runs: Vec<(u64, u64)> = Vec::new();
    for _ in 0..blocks {
        let b = a.block()?;
        match runs.last_mut() {
            Some((s, n)) if *s + *n == b => *n += 1,
            _ => runs.push((b, 1)),
        }
    }
    let cap = stream.extent_blocks.unwrap_or(u64::MAX);
    let mut logical = 0u64;
    for (first, count) in runs {
        if stream.outside == 0 {
            let from = (logical as usize).min(stream.data.len());
            let to = ((logical + count * bs) as usize).min(stream.data.len());
            a.image.put(first * bs, stream.data[from..to].to_vec());
        }
        let mut done = 0;
        while done < count {
            let n = cap.min(count - done);
            let mut k = jkey(stream.id, APFS_TYPE_FILE_EXTENT);
            k.extend(logical.to_le_bytes());
            let mut v = vec![0u8; super::super::volume::FILE_EXTENT_VAL_LEN];
            put64(&mut v, 0, n * bs);
            put64(&mut v, 8, first + done);
            records.push((k, v));
            logical += n * bs;
            done += n;
        }
    }
    Ok(())
}

/// Write the volume at index `index` of `nx_fs_oid`: its identifier and
/// the block of its superblock.
pub(crate) fn write(
    a: &mut Alloc,
    v: &VolumeSpec,
    index: u32,
    time: u64,
) -> Result<(u64, u64), String> {
    let first_block = a.allocated;
    let naming = v.naming();
    let (mut records, streams) = match &v.records {
        Some(r) => (r.clone(), Vec::new()),
        None => {
            let l = files::layout(&v.files, naming, time, a.block_size)
                .map_err(|e| format!("volume {}: {e}", v.name))?;
            (l.records, l.streams)
        }
    };
    // The caller's file extents, whose blocks the container left to them.
    let caller_blocks: u64 = file_extents(&records, a.block_size)?
        .iter()
        .map(|(_, n)| n)
        .sum();
    for s in &streams {
        place(a, s, &mut records).map_err(|e| format!("volume {}: {e}", v.name))?;
        if let Some(seal) = v.seal {
            if s.outside != 0 {
                return Err(format!(
                    "volume {}: a sealed volume hashes its files, and one has its content outside",
                    v.name
                ));
            }
            records.extend(file_infos(s.id, &s.data, a.block_size, seal.hash));
        }
    }
    // The extent-reference tree counts the file extents wherever they are
    // kept, so its records are taken before a seal moves them.
    let derived_refs = match &v.extentref {
        Some(_) => None,
        None => Some(
            extent_refs(&records, a.block_size).map_err(|e| format!("volume {}: {e}", v.name))?,
        ),
    };
    // A sealed volume keeps its file extents in the file extent tree
    // (page 154): `fext_tree_key_t` is the stream and the logical address,
    // `fext_tree_val_t` the length and the block.
    let mut fext = Vec::new();
    if v.seal.is_some() {
        let is_extent = |k: &[u8]| {
            k.len() >= 16 && u64_le(k, 0) >> OBJ_TYPE_SHIFT == u64::from(APFS_TYPE_FILE_EXTENT)
        };
        for (k, val) in records
            .iter()
            .filter(|(k, val)| is_extent(k) && val.len() >= 16)
        {
            let mut key = (u64_le(k, 0) & OBJ_ID_MASK).to_le_bytes().to_vec();
            key.extend(&k[8..16]);
            fext.push((key, val[..16].to_vec()));
        }
        records.retain(|(k, _)| !is_extent(k));
        // By the stream and the address as numbers. As bytes, stream 256
        // came before stream 17: the 13.5 driver then found no extent of
        // a file (card MC12d, stop S12).
        fext.sort_by_key(|(k, _)| (u64_le(k, 0), u64_le(k, 8)));
    }
    if let Some((k, _)) = records.iter().find(|(k, _)| {
        u64_le(k, 0) >> OBJ_TYPE_SHIFT == u64::from(APFS_TYPE_DIR_REC)
            && drec_name(k, naming.hashed).is_err()
    }) {
        return Err(fail(
            &rules::DIR_ENTRY_FORM,
            format!(
                "volume {}: the directory entry key {k:02x?} is not {}",
                v.name,
                if naming.hashed { "hashed" } else { "plain" }
            ),
        ));
    }
    records.sort_by(|x, y| record_order(naming.hashed, &x.0, &y.0));
    if let Some(pair) = records
        .windows(2)
        .find(|p| record_order(naming.hashed, &p[0].0, &p[1].0) == Ordering::Equal)
    {
        return Err(fail(
            &rules::BTREE_ORDER,
            format!(
                "volume {}: two records with the key {:02x?}",
                v.name, pair[0].0
            ),
        ));
    }

    // The file-system tree, virtual: each node an identifier of its own
    // and a block, mapped in the volume's object map.
    // The nodes of a sealed volume's tree have no header, which the
    // object map says of each (OMAP_VAL_NOHEADER); the root's identifier
    // is taken before the others, which a parent names by their distance
    // from it (O21), and the integrity metadata's before that.
    let mut maps: Vec<(u64, u64, u64, u32)> = Vec::new();
    let sealed_ids = v.seal.map(|seal| (seal, a.oid(), a.oid()));
    let node_flags = if v.seal.is_some() {
        OMAP_VAL_NOHEADER
    } else {
        0
    };
    let spec = btree::TreeSpec {
        node_size: a.block_size as usize,
        storage: Storage::Virtual,
        subtype: OBJECT_TYPE_FSTREE,
        fixed: None,
        xid: XID,
        hashed: sealed_ids.map(|(seal, _, root_oid)| btree::Hashed {
            root_oid,
            hash: seal.hash,
        }),
    };
    let tree = btree::write(&spec, &records, &mut || {
        let oid = a.oid();
        let addr = a.block()?;
        maps.push((oid, XID, addr, node_flags));
        Ok((oid, addr))
    })?;
    if let Some(last) = maps.last_mut() {
        // The root is placed last, under the identifier the tree was given.
        last.0 = tree.root_oid;
    }
    for n in &tree.nodes {
        a.put_block(n.addr, n.bytes.clone());
    }
    // The integrity metadata (page 150): its root hash is the hash of the
    // root node (O8).
    let mut sealed = None;
    if let Some((seal, integrity_oid, _)) = sealed_ids {
        let root = tree
            .nodes
            .last()
            .ok_or_else(|| format!("volume {}: a tree with no root", v.name))?;
        let digest = seal.hash.digest(&root.bytes);
        let addr = a.block()?;
        let mut b = a.zeroed();
        header(&mut b, integrity_oid, OBJECT_TYPE_INTEGRITY_META, 0);
        put32(&mut b, 32, INTEGRITY_META_VERSION);
        put32(&mut b, 40, hash_type_value(seal.hash));
        put32(&mut b, 44, ROOT_HASH_AT as u32);
        b[ROOT_HASH_AT..ROOT_HASH_AT + digest.len()].copy_from_slice(&digest);
        object::seal_checksum(&mut b);
        a.put_block(addr, b);
        maps.push((integrity_oid, XID, addr, 0));
        let tree = a.physical_tree(OBJECT_TYPE_FEXT_TREE, Some((16, 16)), &fext)?;
        sealed = Some((integrity_oid, tree.root_oid));
    }
    // A snapshot takes the extent-reference tree the volume had, and the
    // volume a new empty one (page 55, N3); the object map records it in
    // its snapshot tree (N4). The physical extents of the files are then in
    // the snapshot's tree: a revert to the snapshot frees every extent that
    // the volume's own tree names (O51).
    let mut refs = match (&v.extentref, derived_refs) {
        (Some(r), _) => r.clone(),
        (None, Some(r)) => r,
        (None, None) => Vec::new(),
    };
    refs.sort_by(|x, y| record_order(false, &x.0, &y.0));
    let snap_extentref = match v.snapshot {
        Some(_) => {
            let refs = std::mem::take(&mut refs);
            Some(a.physical_tree(OBJECT_TYPE_BLOCKREFTREE, None, &refs)?)
        }
        None => None,
    };
    // The live volume and its snapshot name a file extent tree each: two
    // trees of the same records. `fsck_apfs` counts the blocks of a tree
    // that both name two times (O54).
    let mut snap_fext = None;
    if let (Some((_, live)), Some(_)) = (&mut sealed, &v.snapshot) {
        let copy = a.physical_tree(OBJECT_TYPE_FEXT_TREE, Some((16, 16)), &fext)?;
        snap_fext = Some(std::mem::replace(live, copy.root_oid));
    }
    let snap_xids: &[u64] = if v.snapshot.is_some() { &[XID] } else { &[] };
    let omap = a.omap_of(&maps, 0, snap_xids)?;
    let extentref = a.physical_tree(OBJECT_TYPE_BLOCKREFTREE, None, &refs)?;
    let snap_sblock = match v.snapshot {
        Some(_) => Some(a.block()?),
        None => None,
    };

    // The counts of page 56 (O15): the inodes from MIN_USER_INO_NUM by
    // their type.
    let mut counts = [0u64; 4];
    // Past every record's identifier and every stream's, which a stream of
    // no data names in no key.
    let mut next_obj_id = streams
        .iter()
        .map(|s| s.id + 1)
        .max()
        .unwrap_or(0)
        .max(MIN_USER_INO_NUM);
    for (k, val) in &records {
        let key = u64_le(k, 0);
        let id = key & OBJ_ID_MASK;
        next_obj_id = next_obj_id.max(id + 1);
        if (key >> OBJ_TYPE_SHIFT) as u8 != APFS_TYPE_INODE || id < MIN_USER_INO_NUM {
            continue;
        }
        let slot = match u16_le(val, 80) & S_IFMT {
            S_IFREG => 0,
            S_IFDIR => 1,
            S_IFLNK => 2,
            _ => 3,
        };
        counts[slot] += 1;
    }

    // The snapshot's two records (pages 117 to 119): its inum is the
    // volume's next identifier, which grows by one (N2, O44).
    let inum = next_obj_id;
    let mut snap_records = Vec::new();
    if let (Some(name), Some(er), Some(sblock)) = (&v.snapshot, &snap_extentref, snap_sblock) {
        snap_records = snapshot_records(name, XID, er.root_oid, sblock, inum, time);
        next_obj_id += 1;
    }
    let snap_meta = a.physical_tree(OBJECT_TYPE_SNAPMETATREE, None, &snap_records)?;

    let oid = a.oid();
    let addr = a.block()?;
    // The blocks the writer gave the volume and its file extents (O26).
    // apfs_fs_alloc_count leaves out the block of this superblock, whose
    // object belongs to the container, and that of the snapshot's copy
    // (`fsck_apfs`, card #3020).
    let blocks = a.allocated - first_block + caller_blocks;
    let superblocks = 1 + u64::from(snap_sblock.is_some());

    let mut b = a.zeroed();
    header(&mut b, oid, OBJECT_TYPE_FS, 0);
    put32(&mut b, 32, APFS_MAGIC);
    put32(&mut b, 36, index);
    let group_feature = if v.group.is_some() {
        APFS_FEATURE_VOLGRP_SYSTEM_INO_SPACE
    } else {
        0
    };
    put64(&mut b, 40, v.features | group_feature);
    let mut incompat = 0;
    if v.seal.is_some() {
        incompat |= APFS_INCOMPAT_SEALED_VOLUME;
    }
    if v.case_insensitive {
        incompat |= APFS_INCOMPAT_CASE_INSENSITIVE;
    }
    if v.normalization_insensitive {
        incompat |= APFS_INCOMPAT_NORMALIZATION_INSENSITIVE;
    }
    put64(&mut b, 56, incompat);
    put64(&mut b, 64, time);
    put64(&mut b, 88, blocks - superblocks);
    put32(&mut b, 116, OBJECT_TYPE_BTREE);
    put32(&mut b, 120, OBJ_PHYSICAL | OBJECT_TYPE_BTREE);
    put32(&mut b, 124, OBJ_PHYSICAL | OBJECT_TYPE_BTREE);
    put64(&mut b, 128, omap);
    put64(&mut b, 136, tree.root_oid);
    put64(&mut b, 144, extentref.root_oid);
    put64(&mut b, 152, snap_meta.root_oid);
    put64(&mut b, 176, next_obj_id);
    for (i, n) in counts.iter().enumerate() {
        put64(&mut b, 184 + 8 * i, *n);
    }
    put64(&mut b, 224, blocks);
    b[240..256].copy_from_slice(&v.uuid);
    put64(&mut b, 256, time);
    put64(&mut b, 264, APFS_FS_UNENCRYPTED);
    // apfs_formatted_by (page 66): the writer's name, the time, the last
    // transaction it wrote.
    b[272..272 + FORMATTED_BY.len()].copy_from_slice(FORMATTED_BY.as_bytes());
    put64(&mut b, 304, time);
    put64(&mut b, 312, XID);
    b[704..704 + v.name.len()].copy_from_slice(v.name.as_bytes());
    // apfs_next_doc_id (O26): no file of the writer has a document
    // identifier, so the next one is the first.
    put32(&mut b, 960, MIN_DOC_ID);
    put16(&mut b, 964, v.role);
    if let Some(g) = v.group {
        b[1008..1024].copy_from_slice(&g);
    }
    if let Some((integrity_oid, fext_root)) = sealed {
        put64(&mut b, INTEGRITY_META_OID_AT, integrity_oid);
        put64(&mut b, FEXT_TREE_OID_AT, fext_root);
        put32(&mut b, FEXT_TREE_TYPE_AT, OBJ_PHYSICAL | OBJECT_TYPE_BTREE);
    }
    // The snapshot's copy of the superblock, as of before the snapshot
    // (N1, N3): physical, its identifier its block, no object map,
    // extent-reference tree or snapshot metadata tree, no snapshot
    // counted, the next identifier before its inum, and of a sealed
    // volume the snapshot's own file extent tree (O54).
    if let Some(sblock) = snap_sblock {
        let mut copy = b.clone();
        header(&mut copy, sblock, OBJ_PHYSICAL | OBJECT_TYPE_FS, 0);
        put64(&mut copy, 128, 0);
        put64(&mut copy, 144, 0);
        put64(&mut copy, 152, 0);
        put64(&mut copy, 176, inum);
        if let Some(root) = snap_fext {
            put64(&mut copy, FEXT_TREE_OID_AT, root);
        }
        object::seal_checksum(&mut copy);
        a.put_block(sblock, copy);
        put64(&mut b, NUM_SNAPSHOTS_AT, 1);
    }
    object::seal_checksum(&mut b);
    a.put_block(addr, b);
    Ok((oid, addr))
}

/// The two records of a snapshot named `name` in transaction `xid`
/// (pages 117 to 119), in the tree's order: the metadata record, whose
/// identifier is the transaction, then the name record, whose identifier
/// is [`SNAP_NAME_OID`] (O42, O43).
pub fn snapshot_records(
    name: &str,
    xid: u64,
    extentref: u64,
    sblock: u64,
    inum: u64,
    time: u64,
) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut n = name.as_bytes().to_vec();
    n.push(0);
    let mut meta = vec![0u8; SNAP_META_VAL_LEN];
    put64(&mut meta, 0, extentref);
    put64(&mut meta, 8, sblock);
    put64(&mut meta, 16, time);
    put64(&mut meta, 24, time);
    put64(&mut meta, 32, inum);
    put32(&mut meta, 40, OBJ_PHYSICAL | OBJECT_TYPE_BTREE);
    put16(&mut meta, 48, n.len() as u16);
    meta.extend(&n);
    let mut name_key = jkey(SNAP_NAME_OID, APFS_TYPE_SNAP_NAME);
    name_key.extend((n.len() as u16).to_le_bytes());
    name_key.extend(&n);
    vec![
        (jkey(xid, APFS_TYPE_SNAP_METADATA), meta),
        (name_key, xid.to_le_bytes().to_vec()),
    ]
}
