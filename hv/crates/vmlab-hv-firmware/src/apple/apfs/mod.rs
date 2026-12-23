//! The reader and the checker of an APFS container (phase macos-m1, card
//! MC12a: AW7's reader, AW12, and the comparison of BD4;
//! `hv/docs/plans/phase-macos-m1/DESIGN.md`, the addition of MC10).
//!
//! Source: T6, Apple's published "Apple File System Reference" of
//! 2020-06-22 (SHA-256 `74c3db58...`, TD1). A statement below names the page
//! of the reference it comes from. Where the four containers of the restore
//! image broke a rule (card #1755, read on helios and never copied), the
//! open implementations linux-apfs-rw and apfsprogs were read for facts by
//! MD8 (MQ13 yes), and nothing of them was copied; each such place is a line
//! of [`OPEN`] that names what Apple's containers hold. Every container the
//! tests use is made up by the tests (C2).
//!
//! The parts:
//!
//! - [`object`]: the object header, its checksum, the object types.
//! - [`btree`]: the B-tree node, the walk and the range search.
//! - [`container`]: the container superblock, the newest valid checkpoint,
//!   its ephemeral objects, the object maps.
//! - [`volume`]: the volume superblock, the records of the file-system
//!   tree, a path lookup and a file read, the integrity metadata of a
//!   sealed volume.
//! - [`check`]: the checker. Each invariant that the reference states is a
//!   [`check::Rule`] with a name, and a container that breaks one is
//!   refused by that name.
//! - [`seal`]: the comparison of BD4, the root hash in the system volume
//!   against the payload of the root hash file.
//! - [`fuzzing`]: the body of the fuzz target `apple_apfs`.
//! - [`testing`]: the made-up container of the tests and the fuzz target.
//! - [`spaceman`]: the space manager and the reaper (AW2, AW9), and the
//!   facts of apfsprogs their rules come from ([`spaceman::FACTS`], MQ13).
//! - [`snapshot`]: the snapshots of a volume (AW8), the facts of
//!   apfsprogs and linux-apfs-rw their rules come from
//!   ([`snapshot::FACTS`], MQ13), and a volume as of a snapshot.
//! - [`unicode`]: the normalisation and the hash of a file name (U1 to
//!   U4 of [`unicode::FACTS`]).
//! - [`write`]: the writer of a container (cards MC12b1 and MC12b2: AW1 to
//!   AW5, AW9; card MC12c-w3: AW8's snapshot; card MC12c-w4: AW7's sealed
//!   volume in place), which the reader and the checker accept.
//!
//! Where the reference gives a layout and no rule, or contradicts itself,
//! the reader takes no rule from it and the checker checks nothing there:
//! each such place is a line of [`OPEN`] (MU20 of the design).

pub mod btree;
pub mod check;
pub mod container;
pub mod fuzzing;
pub mod object;
pub mod seal;
pub mod snapshot;
pub mod spaceman;
pub mod unicode;
pub mod volume;
pub mod write;

pub mod testing;
#[cfg(test)]
mod tests;

/// The bytes of a container: a file, a disk image, or a buffer.
pub trait Source {
    /// The size of the source in bytes.
    fn size(&self) -> u64;
    /// Fill `buf` from `offset`, or fail when the source is shorter.
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), String>;
}

impl Source for [u8] {
    fn size(&self) -> u64 {
        self.len() as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), String> {
        let start = usize::try_from(offset).map_err(|_| "an offset past the end".to_string())?;
        let end = start
            .checked_add(buf.len())
            .filter(|end| *end <= self.len())
            .ok_or_else(|| {
                format!(
                    "the container ends at byte {} and a read asks for bytes {start} to {}",
                    self.len(),
                    start as u128 + buf.len() as u128
                )
            })?;
        buf.copy_from_slice(&self[start..end]);
        Ok(())
    }
}

impl Source for &[u8] {
    fn size(&self) -> u64 {
        (**self).size()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), String> {
        (**self).read_at(offset, buf)
    }
}

impl Source for Vec<u8> {
    fn size(&self) -> u64 {
        self.as_slice().size()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), String> {
        self.as_slice().read_at(offset, buf)
    }
}

impl Source for std::fs::File {
    fn size(&self) -> u64 {
        self.metadata().map(|m| m.len()).unwrap_or(0)
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), String> {
        use std::os::unix::fs::FileExt;
        self.read_exact_at(buf, offset)
            .map_err(|e| format!("reading {} bytes at {offset}: {e}", buf.len()))
    }
}

/// A part of another source: a container inside a partition of a disk.
pub struct Window<'a, S: Source + ?Sized> {
    pub inner: &'a S,
    pub offset: u64,
    pub len: u64,
}

impl<S: Source + ?Sized> Source for Window<'_, S> {
    fn size(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), String> {
        let end = offset
            .checked_add(buf.len() as u64)
            .filter(|end| *end <= self.len)
            .ok_or_else(|| format!("a read past the end of the window at {offset}"))?;
        let _ = end;
        self.inner.read_at(self.offset + offset, buf)
    }
}

/// What the reference leaves open, and so what this reader takes no rule
/// from and the checker does not check (MU20 of the design). Each line
/// names the page of the reference.
pub const OPEN: &[&str] = &[
    "O1 the checksum: pages 10, 11 and 22 name \"Fletcher 64\" and give no form; the reader uses Fletcher's check value over 32-bit little-endian words, modulus 2^32-1, over the object after its checksum field ([`object::fletcher64`]); confirmed by the four containers of the restore image (card #1755), every object of which carries it",
    "O2 the space manager: pages 159 to 163 give layouts with no description; the rules the writer follows and the checker checks are the facts S1 to S16 of [`spaceman::FACTS`], read in apfsprogs (MQ13, card MC12b2); whether Apple's driver asks more of a container another writer made is MU20",
    "O3 the reaper: pages 164 to 168 give layouts with no description; the rules are S17 of [`spaceman::FACTS`] (apfsprogs, MQ13); what a reaper with a list holds is in no text the card read, and the checker does not judge one",
    "O4 the directory entry keys: page 78 gives j_drec_key_t and j_drec_hashed_key_t and does not say which a volume uses; apfsprogs (apfsck `read_dir_rec_key`, MQ13, card MC12c-w1) takes the hashed form on a volume that is case-insensitive or normalization-insensitive and the plain form on any other, and so do the reader, the checker and the writer, refusing a key of the other form (`dir-entry-form`); on the four containers of the restore image (card #1755), all case-insensitive, every key is hashed. A case-sensitive volume of Apple's was not read",
    "O5 the order of hashed directory entry keys: page 71 compares j_drec_key_t.name and says nothing of name_len_and_hash; the reader and the checker order hashed keys by the hash and then the name bytes, as apfsck compares them (`keycmp`, MQ13, card MC12c-w1)",
    "O6 the name hash: page 79 names NFD and no case folding, and a null-terminated UTF-32 string; the hash follows apfsprogs (MQ13, card MC12c-w1), the facts U1 to U4 of [`unicode::FACTS`]: full case folding on a case-insensitive volume, Unicode 9.0, and the final null character not hashed; on a case-insensitive volume the checker does not judge the hash of a name that holds a character of U3",
    "O7 the extended fields' data: page 108 says the data is aligned to eight-byte boundaries and not from where, and that xf_used_data counts the array of x_field_t with the data; Apple's containers (card #1755) count the padded data alone, so the reader aligns each field's data to eight bytes from the start of the data, after the array of x_field_t, and takes xf_used_data as the padded data without that array",
    "O8 the root hash and the root node: pages 127 and 150 say a parent holds the hash of each child and that the volume holds a root hash, and not that the root hash is the hash of the root node; the checker reports whether it is and refuses neither; on the three sealed volumes of the restore image (card #1755) it is, and every hashed parent holds the hash of the whole child node",
    "O9 the file data hashes: pages 155 to 158 do not say which bytes a j_file_data_hash_val_t covers. Answered on helios by card #2787 (MC12d) on a sealed volume of the restore image, every one of its 130,582 records: the key's address is the logical byte offset in the stream, hashed_len counts blocks, the records of a stream follow each other from zero to the end of its file extents, a range may lie over two extents, and the hash is over the whole blocks of the range, the bytes past the stream's size included. None but the last of a stream is of other than 4 blocks, which the writer follows and the checker does not ask (`file-data-hash`)",
    "O10 the storage of the file extent tree: page 59 calls apfs_fext_tree_oid a virtual identifier, page 60 gives the tree's type as typically physical; the reader takes the storage from apfs_fext_tree_type, as it does for each tree whose type the volume names",
    "O11 the types of nx_fs_oid: page 32 says the objects are B-trees of file-system records, page 51 and the mount steps of page 27 that they are volume superblocks; the checker takes the second",
    "O12 the masks that the reference gives twice: APFS_SUPPORTED_INCOMPAT_MASK (pages 69 and 70) and APFS_FS_FLAGS_VALID_MASK (pages 61 and 63); the checker uses the wider of each",
    "O13 the key order of the file extent tree: page 123 names the order of object maps, free queues and file-system records only; the checker does not check it, and the reader scans that tree",
    "O14 file extents of the same object: page 71 compares file-system records by identifier and type only, so the order of a file's extents is not stated; the reader sorts them by logical address",
    "O15 the inode counts of a volume (apfs_num_files and the others, page 56): which inodes count, the root and the private directory among them, is not said; the checker does not check them",
    "O16 the size limits JOBJ_MAX_KEY_SIZE and JOBJ_MAX_VALUE_SIZE (page 98) have no description; the checker does not check them",
    "O17 XATTR_MAX_EMBEDDED_SIZE: page 95 says an embedded value is smaller than it, page 97 that it is the largest embedded size; the checker refuses a value larger than it",
    "O18 which extents a sealed volume reads its file data from: the reference gives the file extent tree (page 154) and does not say when it replaces the j_file_extent records; the reader uses the records of the file-system tree and, for an object that has none, the file extent tree",
    "O19 the transaction of a checkpoint-mapping block: page 26 says a checkpoint is a superblock and its mapping blocks, not that they share a transaction identifier; the checker does not compare them",
    "O20 the payload of the root hash file (BD4): what the Image4 payload of that file holds is not in the reference; the comparison takes it as the bare root hash, unconfirmed until MC2 or BR2",
    "O21 the child identifier of a sealed volume's file-system tree: page 127 says binv_child_oid is the object identifier of the child node; every hashed parent of Apple's sealed volumes (card #1755) holds the child's identifier less the identifier of the root node, apfs_root_tree_oid, and the reader adds it back ([`volume::Volume::fs_loader`])",
    "O22 the reserved inode numbers of a volume group's system volume: page 96 adds UNIFIED_ID_SPACE_MARK to them, and says ROOT_DIR_PARENT is the root's parent with no inode; Apple's system volumes with APFS_FEATURE_VOLGRP_SYSTEM_INO_SPACE (card #1755) keep the root and the private directory at 2 and 3, give both the parent ROOT_DIR_PARENT, and name both by directory entries in ROOT_DIR_PARENT; the reader and the checker take the plain numbers or the marked ones, and directory entries in ROOT_DIR_PARENT that name those two",
    "O23 the volume group flag: page 59 says APFS_FEATURE_VOLGRP_SYSTEM_INO_SPACE is set exactly when apfs_volume_group_id is nonzero; Apple's system volumes of the restore image (card #1755) set the flag with a zero group; the checker refuses only a group without the flag",
    "O24 the role of a sealed volume: page 150 says it is APFS_VOL_ROLE_SYSTEM; Apple's cryptex volumes (card #1755) are sealed with no role; the checker takes the system role or none",
    "O25 the sizes of the checkpoint areas: page 30 gives nx_xp_desc_blocks and nx_xp_data_blocks and no size for them; the writer ([`write`]) takes the sizes of S19",
    "O26 the starting values of a new volume's fields that page 52 to 58 describe and give none for: apfs_next_doc_id is written MIN_DOC_ID (the check of the file system that the guest runs at its start refuses a smaller one, card MC12e S14), apfs_fs_reserve_block_count, apfs_fs_quota_block_count and apfs_meta_crypto zero, apfs_total_blocks_alloced as the blocks the writer gave the volume and apfs_fs_alloc_count as those less the volume superblock's own and its snapshot's copy of it (fsck_apfs counts so, card #3020), apfs_num_files and the other counts (O15) as the inodes from MIN_USER_INO_NUM by their type, apfs_next_obj_id as one past the largest identifier of a record and at least MIN_USER_INO_NUM",
    "O27 the order of hashed directory entry keys that the writer writes: the hash and then the name, as the checker checks it (O5)",
    "O28 the empty volume: page 96 names the root directory and the private directory and says ROOT_DIR_PARENT is the root's parent; it gives no parent for the private directory and no names for them; the writer gives both the parent ROOT_DIR_PARENT and names them `root` and `private-dir` by entries in ROOT_DIR_PARENT, as mkapfs does and apfsck asks (`parse_dentry_record`, MQ13, card MC12c-w1), the form Apple's system volumes of a group carry (O22)",
    "O29 the disk around the container: the reference names the APFS partition type and nothing of the disk; the writer writes one GPT partition at a multiple of the block size, and what else a disk of an M1 needs (MU22) is not written",
    "O30 the form of the space manager: page 159 gives sm_version, sm_struct_size and the allocation zones of sm_datazone with no rule; the writer writes the form without SM_FLAG_VERSIONED, as apfsprogs' mkapfs does (S14), and no allocation zone; the checker takes either form and checks no allocation zone",
    "O31 the place of the space manager's arrays: the reference gives the offset fields and not where the arrays lie; the writer puts them right after the structure without sm_version, from byte 336, in the order transactions, current bitmap indices, free list, CIB addresses (as mkapfs does, S14); the checker asks only S4",
    "O32 the order of the parts in the internal pool: the writer puts the chunk bitmaps first, in chunk order, then the chunk-info blocks, then the CIB address blocks, as mkapfs does; no text gives an order, and the checker asks only that they lie in the pool and that its bitmap marks them (S12)",
    "O33 the free queues' node limits (S16) are formulas apfsprogs measured from Apple's newfs_apfs, not a rule of a text; the minimum block count of nx_ephemeral_info (page 34) follows the main queue's limit in a container of 128 MiB or less",
    "O34 the reaper of a new container: nr_next_reap_id 1 and NR_BHM_FLAG are apfsprogs' (S17); the checker asks a reaper with no list for a nonzero nr_next_reap_id and not for 1, since a used container's may be higher, and judges no reaper with a list",
    "O35 what the checker counts as in use (S8): block zero, the checkpoint areas whole, the internal pool and its ring, the physical tree nodes, the object maps and every block their entries name that is not deleted, the file extents, the file extent tree's extents, the free queues, the EFI jumpstart and its extents, the chunk-info and CIB address blocks; where a container names blocks it does not reach (object map snapshots, encryption rolling, a reaper with a list, the keylocker, the media keybag, a blocked-out range, the eviction tree, Fusion), or breaks another rule, a block marked in use with no user is a note and not a refusal; the tier-2 device's sm_addr_offset, which mkapfs sets after the main device's array, is not judged; sm_fs_reserve_block_count and sm_fs_reserve_alloc_count are not checked against the volumes",
    "O36 the place and the least size of the checkpoint data area (O25): the writer puts the space manager, the reaper and the two free queue roots into it in that order, where mkapfs puts the reaper first; it makes the area at least four such checkpoints long and moves either area past the blocks of a kept volume. No text names the least size: macOS 13.5 mounts a container whose area is eight blocks, two checkpoints, and then fails syncs and writes with ENOSPC while blocks are free (card #2999, G221)",
    "O37 the name of an inode: page 76 says INO_EXT_TYPE_NAME holds the name of a hard link and that the inode holds the name of the primary link, and page 111 that the field is used only for hard links; apfsck asks every inode for the field with the name of its primary link (`free_inode_names`, MQ13); the writer writes it on every inode, flagged XF_DO_NOT_COPY, its extended fields in the order of their types, which no text gives; the checker asks it of a file of more than one link only, and where present compares it with the primary link",
    "O38 directory stats: page 81 gives j_dir_stats_val_t and no rule for which directories keep it or what INO_EXT_TYPE_DIR_STATS_KEY holds; from apfsck (`collect_dirstats`, `read_dir_stats_xfield`, MQ13, whose author had not seen one): the field holds the identifier of the stats record, every directory below one that keeps stats keeps the same, one of them has INODE_DIR_STATS_ORIGIN, and num_children sums the nchildren of the directories that keep it; the writer gives the stats the origin's inode number, writes chained_key and gen_count zero, and refuses stats that start inside other stats; total_size counts a file once in each directory that names it (page 81), where apfsck counts it once in its primary parent; the checker does not judge chained_key or gen_count",
    "O39 the directory stats record: page 81 says the type in its key is APFS_TYPE_DIR_REC and page 86 that its value is a j_drec_val_t; the reader, the checker and the writer take the type APFS_TYPE_DIR_STATS and the value j_dir_stats_val_t, as apfsck does",
    "O40 the order of sibling-link keys: page 71 orders by identifier and type only; the writer orders them by the sibling identifier as a number, which apfsck guesses (`read_sibling_link_key`), and the checker does not judge it",
    "O41 the storage of the snapshot metadata tree: page 55 calls apfs_snap_meta_tree_oid a virtual identifier, and the volume names the tree's type in apfs_snap_meta_tree_type, which apfsprogs and linux-apfs-rw take as OBJ_PHYSICAL | OBJECT_TYPE_BTREE (N7); the reader takes the storage the type names, as for O10, and the writer and the checker take the physical tree",
    "O42 the identifier of a snapshot name key: page 119 says it is ~0ULL, which obj_id_and_type cannot hold beside the type; the writer writes OBJ_ID_MASK and the checker asks it, as apfsprogs does (N5)",
    "O43 the order of the snapshot metadata tree's keys: page 71 orders file-system records by identifier and type, and says nothing of two snapshot name keys; the writer orders them by name, and the checker checks the order by identifier and type only",
    "O44 the snapshot of a new volume: no text gives inum (\"No overview available\", page 118), the transaction of a snapshot that a writer makes in the first transaction, or what a snapshot's extent-reference tree holds for extents that no j_phys_ext_t record names yet (AW6); the writer takes the snapshot in transaction XID, the volume's own, gives inum the volume's apfs_next_obj_id and grows that by one (N2), and moves the volume's extent-reference tree to the snapshot as the writer makes it, empty, with a new empty one for the volume (page 55, N3); the copy of the superblock counts no snapshot and holds the apfs_next_obj_id before it (N3); apfs_snap_meta_ext_oid is written zero (N8); whether Apple's driver boots from such a snapshot is MU20, for MC12c by a boot",
    "O45 a file of no data: no text says whether it has a data stream; the writer gives it none, no INO_EXT_TYPE_DSTREAM and no dstream-id record, as linux-apfs-rw makes a file before its first write (`i_has_dstream`); the checker takes either",
    "O46 where an extended attribute's value goes: page 82 gives XATTR_MAX_EMBEDDED_SIZE and no rule for a smaller value in a stream; the writer embeds a value that fits unless asked for a stream, and the checker takes a stream of any size",
    "O47 the extended attributes apfsck gives a meaning (`parse_xattr_record`: the symbolic link target, decmpfs, the resource fork, the security attribute, Finder info) ask inode flags and sizes the writer does not write; it refuses those names",
    "O48 `total_bytes_written` and `total_bytes_read` of j_dstream_t (page 106) have no rule; the writer writes the size and zero, as a stream written once, and the checker does not judge them",
    "O49 the data streams of a sealed volume: their extents are in the file extent tree (O18) and no text or open implementation says whether such a volume has dstream-id records or physical extents; the checker judges dstream-id records, file extents against their stream and the extent-reference tree on unsealed volumes only, and an extent-reference tree with APFS_KIND_UPDATE records (a volume with snapshots) has its records checked and its reference counts not judged",
    "O50 how many physical extents cover a stream: page 103 gives j_phys_ext_val_t and no rule; the writer writes one for each physically contiguous run of one stream, as linux-apfs-rw extends one while it writes, and the checker, as apfsck does, takes any split whose extents each count the streams that use them",
    "O51 the physical extents of a volume with a snapshot: the snapshot takes the extent-reference tree the volume had (page 55, O44, N3), so the writer puts the extents of the files into the snapshot's tree and the volume's own is empty; until card #2999 it was the other way round, and macOS 13.5, which reverts the live system volume to its snapshot at the end of its first start, then freed every block of the system's files (G320); the checker reads the extents of all trees of the volume together, as apfsck does (`v_extent_table`), and refuses a new extent in the volume's own tree while its file-system tree is still the snapshot's (`snap-extentref`)",
    "O52 the transaction of a container composed around a volume kept in place (AW7, card MC12c-w4): the reader looks up a volume's virtual objects as of the checkpoint's transaction (page 44), so the composed checkpoint, its mapping block and its ephemeral objects are of the source checkpoint's transaction and nx_next_xid one past it, while the writer's other objects stay at transaction 1; the container's object map names the kept volume at the transaction of the source's entry; no text says whether Apple's driver takes a checkpoint newer than most of its objects in a container another writer made (MU20)",
    "O53 the volume group of a kept system volume: the data volume can join it only through the group the kept superblock names, since the writer changes no kept block; Apple's system volumes of the restore image set APFS_FEATURE_VOLGRP_SYSTEM_INO_SPACE with a zero group (O23), and then the composed data volume is in no group; how a first boot pairs such a system volume with its data volume is in no text (MU15, MU20, MC12c by a boot); answered by a boot of card MC12i (#2825, stop S22): it does not pair them, so the composer of `write::disk`, which makes the system volume again and keeps no superblock, gives both the group of FB12",
    "O54 the file extent tree of a sealed volume with a snapshot: page 59 gives each superblock its apfs_fext_tree_oid and no text says whether the volume and its snapshot may name one tree; the writer gives each a tree of its own with the same records, as the volumes are on a disk the guest has used, since fsck_apfs counts the blocks of a shared tree of more than one node two times (card #3020)",
];

/// The payload of an Image4 container, as the root hash file of BD4 is
/// (T1). An encrypted or compressed payload is refused: a root hash is
/// neither (O20).
pub(crate) fn im4p_payload(file: &[u8]) -> Result<Vec<u8>, String> {
    let found = super::im4p::parse(file)?;
    if found.encrypted || found.compression.is_some() {
        return Err(format!(
            "the {} payload of the root hash file is encrypted or compressed",
            found.kind
        ));
    }
    Ok(found.payload.to_vec())
}

/// A little-endian `u16` at `at`, or zero past the end. Every caller checks
/// lengths first, so zero is never read as a value.
pub(crate) fn u16_at(bytes: &[u8], at: usize) -> u16 {
    bytes
        .get(at..at + 2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .unwrap_or(0)
}

pub(crate) fn u32_at(bytes: &[u8], at: usize) -> u32 {
    bytes
        .get(at..at + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .unwrap_or(0)
}

pub(crate) fn u64_at(bytes: &[u8], at: usize) -> u64 {
    bytes
        .get(at..at + 8)
        .map(|b| u64::from_le_bytes(b.try_into().unwrap_or([0; 8])))
        .unwrap_or(0)
}
