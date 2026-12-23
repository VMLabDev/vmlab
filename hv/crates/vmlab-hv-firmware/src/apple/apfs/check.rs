//! The checker: every invariant that the reference states, each a [`Rule`]
//! with a name and the page it comes from. [`check`] reads a container and
//! returns a [`Report`]; a container that breaks a rule is refused by the
//! rule's name. What the reference leaves open is not checked (see
//! [`super::OPEN`]).

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};

use super::btree::{self, Entry, Info, Loader};
use super::container::{
    self, Container, NX_CRYPTO_SW, NX_SUPPORTED_INCOMPAT_MASK, OMAP_MANUALLY_MANAGED,
    OMAP_VAL_DEFINED, OMAP_VALID_FLAGS, Omap,
};
use super::object::{self, Header, Storage};
use super::spaceman::Blocks;
use super::volume::{self, HashType, Inode, Volume};
use super::{Source, u16_at, u32_at, u64_at};

mod snapshot;
mod space;

/// An invariant of the reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rule {
    pub name: &'static str,
    pub page: u16,
    pub text: &'static str,
}

macro_rules! rules {
    ($($id:ident = $name:literal, $page:literal, $text:literal;)*) => {
        /// The rules, one constant each.
        pub mod rules {
            use super::Rule;
            $(pub const $id: Rule = Rule { name: $name, page: $page, text: $text };)*
            /// Every rule.
            pub const ALL: &[Rule] = &[$($id),*];
        }
    };
}

rules! {
    UNREADABLE = "unreadable", 0, "the reader cannot read the container at all";
    BLOCK_SIZE = "block-size", 39, "nx_block_size is from NX_MINIMUM_BLOCK_SIZE to NX_MAXIMUM_BLOCK_SIZE";
    CONTAINER_SIZE = "container-size", 39, "the container is at least NX_MINIMUM_CONTAINER_SIZE";
    NX_MAGIC = "nx-magic", 28, "nx_magic is NX_MAGIC";
    BLOCK_ZERO = "block-zero", 22, "block zero is a container superblock with a correct checksum";
    OBJECT_CHECKSUM = "object-checksum", 10, "an object with a header carries its Fletcher 64 checksum";
    OBJECT_STORAGE = "object-storage", 20, "an object's type sets at most one of OBJ_EPHEMERAL and OBJ_PHYSICAL, and the storage its place names";
    OBJECT_TYPE = "object-type", 14, "an object is of the type its place names";
    PHYSICAL_OID = "physical-oid", 12, "a physical object's identifier is its block address";
    XID_VALID = "xid-valid", 12, "a transaction identifier on disk is not zero and is below nx_next_xid";
    OID_RESERVED = "oid-reserved", 13, "an ephemeral or virtual identifier other than the superblock's is at least OID_RESERVED_COUNT and below nx_next_oid";
    NX_INCOMPATIBLE = "nx-incompatible", 38, "nx_incompatible_features holds only NX_SUPPORTED_INCOMPAT_MASK";
    NX_TEST_FIELDS = "nx-test-fields", 32, "nx_test_type and nx_test_oid are zero on disk";
    NX_CRYPTO_SW = "nx-crypto-sw", 37, "NX_CRYPTO_SW is not set on a container with no volumes, and when set every file extent's crypto_id is CRYPTO_SW_ID on a volume that is not unencrypted (the 13.5 driver writes zero on an unencrypted one)";
    NX_MAX_FILE_SYSTEMS = "nx-max-file-systems", 32, "nx_max_file_systems is the container's size divided by 512 MiB, rounded up, and at most NX_MAX_FILE_SYSTEMS";
    NX_EPHEMERAL_INFO = "nx-ephemeral-info", 34, "nx_ephemeral_info[0] records the minimum block count, NX_MAX_FILE_SYSTEM_EPH_STRUCTS and NX_EPH_INFO_VERSION_1";
    CHECKPOINT_AREA = "checkpoint-area", 30, "the checkpoint descriptor and data areas are inside the container";
    CHECKPOINT_INDICES = "checkpoint-indices", 31, "the checkpoint's indices and lengths fit their areas, and its superblock is inside it";
    CHECKPOINT_MAP = "checkpoint-map", 42, "the blocks of a checkpoint are checkpoint-mapping blocks, the last alone marked CHECKPOINT_MAP_LAST";
    CHECKPOINT_MAPPING = "checkpoint-mapping", 41, "a mapping's object is in the checkpoint's part of the data area, with the identifier, type and subtype of the mapping";
    SPACEMAN = "spaceman", 32, "nx_spaceman_oid names an ephemeral space manager of the checkpoint";
    REAPER = "reaper", 32, "nx_reaper_oid names an ephemeral reaper of the checkpoint";
    SPACEMAN_FLAGS = "spaceman-flags", 159, "sm_flags holds only SM_FLAG_VERSIONED, and a versioned space manager's sm_struct_size is its structure's size (S14)";
    SPACEMAN_GEOMETRY = "spaceman-geometry", 159, "sm_block_size is the container's block size, sm_blocks_per_chunk eight times it, sm_chunks_per_cib and sm_cibs_per_cab what a block holds (S1, S2)";
    SPACEMAN_OFFSETS = "spaceman-offsets", 159, "an array the space manager names by an offset lies past its structure, aligned, inside the object (S4, S11, S14)";
    SPACEMAN_DEVICE = "spaceman-device", 160, "the main device counts the container's blocks, its chunk, CIB and CAB counts follow from them and its chunk-info blocks cover them, and the tier-2 device of a container without Fusion is zero (S3, O35)";
    CHUNK_INFO_BLOCK = "chunk-info-block", 161, "a chunk-info block or CIB address block is of its type with subtype zero, its index, full but for the last, of a transaction not above the space manager's and equal to the newest of what it holds (S5)";
    CHUNK_INFO = "chunk-info", 161, "a chunk-info entry follows the previous chunk, covers a whole chunk but for the last, has a transaction, and a bitmap in the internal pool or none (S6)";
    FREE_COUNT = "free-count", 160, "ci_free_count counts the free blocks of its chunk's bitmap and sm_free_count sums them (S6, S7)";
    INTERNAL_POOL = "internal-pool", 160, "the internal pool and its ring of 16 bitmap copies are of the sizes the devices ask, inside the container, with a sound free list, and its current bitmap marks exactly the chunk bitmaps, CIBs, CABs and its free queue's blocks (S9 to S13)";
    FREE_QUEUE = "free-queue", 162, "the internal pool's and the main device's free queues are ephemeral trees of 16-byte keys and 8-byte values whose sfq_count, sfq_oldest_xid and node limit match them, and the tier-2 queue of a container without Fusion is zero (S15, S16)";
    ALLOCATION_BITMAP = "allocation-bitmap", 160, "every block in use is marked in the bitmap, and when the checker reaches every block's user no other block is (S8, O35)";
    REAPER_STATE = "reaper-state", 164, "nr_flags holds only defined flags with NR_BHM_FLAG, nr_state_buffer_size is the rest of the block, and a reaper with no list is empty (S17, O34)";
    EFI_JUMPSTART = "efi-jumpstart", 24, "nx_efi_jumpstart, when set, names an nx_efi_jumpstart_t with its magic, version 1 and extents that hold the driver";
    OMAP_OBJECT = "omap-object", 49, "an object map is physical, its flags are valid, OMAP_MANUALLY_MANAGED is set on the container's and not on a volume's";
    OMAP_TREE = "omap-tree", 46, "an object map's tree holds omap_key_t keys and omap_val_t values";
    OMAP_ENTRY = "omap-entry", 47, "an object map value's size is a multiple of the block size and not below it, its flags are defined, its address inside the container";
    OMAP_TARGET = "omap-target", 44, "the object an object map entry names is a virtual object with that identifier";
    BTREE_NODE_TYPE = "btree-node-type", 132, "a root node is OBJECT_TYPE_BTREE with BTNODE_ROOT, other nodes OBJECT_TYPE_BTREE_NODE without it, and BTNODE_LEAF is set on leaves alone";
    BTREE_LEVEL = "btree-level", 124, "a child's btn_level is one below its parent's";
    BTREE_FIXED = "btree-fixed", 126, "BTNODE_FIXED_KV_SIZE is set as the tree's key and value sizes demand";
    BTREE_STORAGE = "btree-storage", 130, "a tree sets at most one of BTREE_EPHEMERAL and BTREE_PHYSICAL, never BTREE_NONPERSISTENT on disk, and its nodes are of that storage";
    BTREE_GHOST = "btree-ghost", 130, "a ghost appears only in a tree with BTREE_ALLOW_GHOSTS";
    BTREE_AREAS = "btree-areas", 124, "keys lie before the shared free space and values after it";
    BTREE_ORDER = "btree-order", 123, "the keys of a tree are sorted, and a child's keys lie between its parent's key for it and the next";
    BTREE_COUNTS = "btree-counts", 127, "bt_key_count and bt_node_count count the tree, bt_longest_key and bt_longest_val are not below any key or value";
    BTREE_SUBTYPE = "btree-subtype", 41, "every node of a tree has the subtype of the tree";
    BTREE_NOHEADER = "btree-noheader", 131, "BTREE_NOHEADER and BTNODE_NOHEADER go together, and such a node's header is zero";
    BTREE_HASHED = "btree-hashed", 150, "BTREE_HASHED and BTNODE_HASHED on nonleaf nodes go together";
    BTREE_NODE_SIZE = "btree-node-size", 126, "a tree's nodes are bt_node_size bytes";
    BTREE_TRANSIENT = "btree-transient", 133, "BTNODE_CHECK_KOFF_INVAL never appears on disk";
    NODE_HASH = "node-hash", 127, "a hashed parent holds the hash of each whole child node";
    APFS_MAGIC = "apfs-magic", 52, "apfs_magic is APFS_MAGIC";
    APFS_OBJECT = "apfs-object", 16, "a volume superblock is a virtual object of type OBJECT_TYPE_FS";
    APFS_FS_INDEX = "apfs-fs-index", 53, "apfs_fs_index is the volume's index in nx_fs_oid";
    APFS_INCOMPATIBLE = "apfs-incompatible", 69, "apfs_incompatible_features holds only defined flags";
    APFS_DEFRAG_PRERELEASE = "apfs-defrag-prerelease", 67, "APFS_FEATURE_DEFRAG_PRERELEASE is not set";
    APFS_FS_FLAGS = "apfs-fs-flags", 61, "apfs_fs_flags holds only defined flags";
    APFS_ROLE = "apfs-role", 63, "a volume has at most one role, of the defined values";
    VOLUME_GROUP = "volume-group", 59, "a nonzero apfs_volume_group_id has APFS_FEATURE_VOLGRP_SYSTEM_INO_SPACE set (the converse, O23)";
    SEALED_FIELDS = "sealed-fields", 59, "apfs_integrity_meta_oid and apfs_fext_tree_oid are zero unless APFS_INCOMPAT_SEALED_VOLUME is set";
    SEALED_VOLUME = "sealed-volume", 150, "a sealed volume is a system volume or has no role (O24), with integrity metadata, a file extent tree, and a file-system tree with BTREE_HASHED and BTREE_NOHEADER";
    FS_TREE = "fs-tree", 16, "the file-system tree's nodes are of subtype OBJECT_TYPE_FSTREE";
    FS_RECORD = "fs-record", 84, "a file-system record has a valid type and the key and value its type lays out";
    ROOT_DIRECTORY = "root-directory", 96, "the root directory's inode exists, is a directory, and its parent is ROOT_DIR_PARENT (its number, O22)";
    PRIVATE_DIRECTORY = "private-directory", 96, "the private directory's inode exists and is a directory (its number, O22)";
    INODE = "inode", 89, "an inode's mode names a defined file type, its flags are valid, INODE_HAS_RSRC_FORK and INODE_NO_RSRC_FORK are not both set, INODE_MAINTAIN_DIR_STATS only on a directory";
    XFIELDS = "xfields", 109, "an object's extended fields fit, each type once, and xf_used_data counts them";
    DSTREAM = "dstream", 106, "a data stream's alloced_size is not below its size, and only a regular file has one (apfsck); on an unencrypted volume its default_crypto_id is zero (fsck_apfs)";
    DSTREAM_ID = "dstream-id", 105, "on an unsealed volume a file's data stream has a dstream-id record whose refcnt counts the inodes that name it, an extended attribute's stream has none and one user, no stream is both, every dstream-id record names a stream in use, and a stream's identifier is at least MIN_USER_INO_NUM (apfsck)";
    FILE_EXTENTS = "file-extents", 104, "on an unsealed volume every file extent belongs to a data stream in use, and a stream's extents have blocks, start at logical address zero, follow each other with no gap or overlap and add up to its alloced_size; an extended attribute's stream has no hole (apfsck)";
    PHYS_EXTENT = "phys-extent", 103, "a record of the extent-reference tree is a j_phys_ext_key_t and j_phys_ext_val_t of APFS_TYPE_EXTENT, of kind APFS_KIND_NEW with an owner from MIN_USER_INO_NUM below apfs_next_obj_id or of kind APFS_KIND_UPDATE with OWNING_OBJ_ID_INVALID, with blocks inside the container and a nonzero refcnt, and no two new extents overlap (apfsck)";
    EXTENT_REFS = "extent-refs", 103, "on an unsealed volume every block of a file extent lies in a physical extent of the volume's extent-reference tree, and each new physical extent's refcnt counts the data streams whose extents lie in it (apfsck) or the file extents that use each of its blocks (page 103 does not say which)";
    DIR_ENTRY = "dir-entry", 79, "a directory entry is in a directory, or in ROOT_DIR_PARENT naming the root or the private directory (O22), names an existing inode of its type, its name is null-terminated UTF-8, RESERVED_10 is clear";
    NAME_HASH = "name-hash", 79, "a hashed directory entry key holds the hash of its name: decomposed, and folded on a case-insensitive volume (U1 to U4, O6)";
    DIR_ENTRY_FORM = "dir-entry-form", 78, "a directory entry key is hashed on a case-insensitive or normalization-insensitive volume and plain on any other, its length field agreeing with its length (O4)";
    NAME_LENGTH = "name-length", 78, "a directory entry's name is at most NAME_MAX, 255 bytes, before its null character (apfsck)";
    NAME_UNIQUE = "name-unique", 69, "no two entries of a directory have one name as the volume compares names: on a volume with hashed keys the same decomposed name, folded on a case-insensitive one";
    DIR_LINKS = "dir-links", 76, "a directory is named by at most one directory entry: only a file has hard links";
    PRIMARY_LINK = "primary-link", 76, "an inode's parent_id is the directory of its primary link, its one entry or the sibling with the lowest identifier, and its INO_EXT_TYPE_NAME, which a file of more than one link has, is that link's name (O37)";
    SIBLING_LINK = "sibling-link", 115, "each entry of a file of more than one link carries DREC_EXT_TYPE_SIBLING_ID naming a sibling-link record of that file with the entry's parent and name, and the file has no other sibling-link record";
    SIBLING_MAP = "sibling-map", 116, "each sibling identifier has a sibling-map record naming its file and each sibling-map record a sibling-link record, with identifiers from MIN_USER_INO_NUM and below apfs_next_obj_id (apfsck)";
    DIR_STATS = "dir-stats", 81, "a directory has INODE_MAINTAIN_DIR_STATS exactly when INO_EXT_TYPE_DIR_STATS_KEY names a stats record, keeps its parent's stats or is their one origin, and a record's num_children and total_size count the entries and file sizes of the directories that keep it (O38)";
    DIR_CHILDREN = "dir-children", 75, "a directory's nchildren counts its entries";
    LINK_COUNT = "link-count", 76, "a file's nlink counts the entries that name it, with or without those of the private directory, where the implementation keeps a file that was deleted while open (page 96)";
    PARENT = "parent", 74, "an inode's parent_id names a directory, or is ROOT_DIR_PARENT for the root and the private directory (O22)";
    SYMLINK = "symlink", 72, "a symbolic link has the extended attribute SYMLINK_EA_NAME";
    XATTR = "xattr", 82, "an extended attribute's name is null-terminated and at most 256 bytes with it (apfsck), exactly one of XATTR_DATA_EMBEDDED and XATTR_DATA_STREAM is set, an embedded value is xdata_len bytes and not above XATTR_MAX_EMBEDDED_SIZE, a stream's is a j_xattr_dstream_t of xdata_len bytes";
    FILE_EXTENT = "file-extent", 104, "a file extent's length is a multiple of the block size and its blocks are inside the container";
    NEXT_OBJECT_ID = "next-object-id", 55, "every inode number is below apfs_next_obj_id";
    INTEGRITY_META = "integrity-meta", 151, "the integrity metadata is of its type, of a defined version and hash type, the root hash inside it, APFS_SEAL_BROKEN set exactly when im_broken_xid is";
    FEXT_TREE = "fext-tree", 154, "the file extent tree's nodes are of subtype OBJECT_TYPE_FEXT_TREE and its extents are whole blocks inside the container";
    SNAP_META_TREE = "snap-meta-tree", 55, "the snapshot metadata tree and the extent-reference trees are OBJ_PHYSICAL | OBJECT_TYPE_BTREE (O41, N7), and the snapshot metadata tree holds only snapshot metadata and name records (N5)";
    SNAP_METADATA = "snap-metadata", 117, "a snapshot metadata record's key is a j_key_t of a nonzero transaction not past the checkpoint's, its value j_snap_metadata_val_t and a null-terminated UTF-8 name that name_len counts, its flags of snap_meta_flags, and its inum nonzero, below apfs_next_obj_id and no inode's number (N2, N5)";
    SNAP_NAME = "snap-name", 119, "a snapshot name record's key has the identifier ~0 (O42) and a null-terminated UTF-8 name that name_len counts, at most 256 bytes, and its value is a transaction; each snapshot has one metadata record and one name record of the same name that names its transaction (N5, N6)";
    SNAP_SUPERBLOCK = "snap-superblock", 117, "sblock_oid names a physical volume superblock of the volume's apfs_fs_index with APFS_MAGIC, of a transaction not past the snapshot's, whose apfs_omap_oid, apfs_extentref_tree_oid and apfs_snap_meta_tree_oid are zero, and whose file-system tree the volume's object map finds as of the snapshot (N1)";
    SNAP_EXTENTREF = "snap-extentref", 55, "a snapshot's extent-reference tree is a physical tree of subtype OBJECT_TYPE_BLOCKREFTREE, not the volume's own tree and not another snapshot's, and while the volume's file-system tree is still the snapshot's, the volume's own tree has no extent of kind APFS_KIND_NEW (N2, N3, O51)";
    SNAP_COUNT = "snap-count", 56, "apfs_num_snapshots counts the snapshot metadata records (N6), and apfs_snap_meta_ext_oid is zero on a volume with none (N8)";
    OMAP_SNAPSHOT = "omap-snapshot", 45, "the container's object map has no snapshot (page 49); a volume's object map with snapshots names a physical snapshot tree of type OBJ_PHYSICAL | OBJECT_TYPE_BTREE and subtype OBJECT_TYPE_OMAP_SNAPSHOT with 8-byte keys and 16-byte values, om_snap_count its keys and om_most_recent_snap the largest; each key is a nonzero transaction not past the checkpoint's, each value's oms_flags defined and oms_pad and oms_oid zero (page 47, N4); each snapshot metadata record has its key there and each key its record (N6)";
    FILE_INFO = "file-info", 157, "a file-info record is of type APFS_FILE_INFO_DATA_HASH with the hash size of the volume's hash type";
    FILE_DATA_HASH = "file-data-hash", 157, "on a sealed volume the file data hashes of a stream follow each other from logical address zero to the end of its file extents, each over whole blocks, and each holds the hash of the blocks of its range (O9); the resource fork stream of a compressed file (an attribute com.apple.decmpfs on its inode) is hashed as its decoded data, from zero to the end of the decoded data in whole blocks, the last padded with zeros, because the 13.5 kernel verifies a compressed file after it decodes it, at the decoded offset (open XNU decmpfs.c, VNOP_VERIFY; card MC12m, measured by a boot)";
}

/// A reader's refusal that names the rule it breaks: `[name] detail`.
pub fn fail(rule: &Rule, detail: impl Into<String>) -> String {
    format!("[{}] {}", rule.name, detail.into())
}

/// Whether each block of `p` lies in as many file extents of the data streams
/// `ids` as its refcnt says.
fn each_block_used(
    streams: &Streams,
    ids: &HashSet<u64>,
    p: &volume::PhysExtent,
    block_size: u32,
) -> bool {
    // The file extents that start in the block, less those that ended.
    let mut change: BTreeMap<u64, i64> = BTreeMap::from([(p.addr, 0), (p.addr + p.blocks, 0)]);
    for &(_, len, phys) in ids.iter().flat_map(|id| &streams.extents[id]) {
        let start = phys.max(p.addr);
        let end = (phys + len / u64::from(block_size)).min(p.addr + p.blocks);
        if phys != 0 && start < end {
            *change.entry(start).or_default() += 1;
            *change.entry(end).or_default() -= 1;
        }
    }
    let mut used = 0;
    change.range(..p.addr + p.blocks).all(|(_, by)| {
        used += by;
        used == i64::from(p.refcnt)
    })
}

/// One broken rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Violation {
    pub rule: &'static str,
    pub page: u16,
    pub detail: String,
}

/// What the checker found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub violations: Vec<Violation>,
    /// What the checker saw and does not judge: passed-over checkpoints,
    /// a broken seal, the root hash against the root node (O8).
    pub notes: Vec<String>,
}

impl Report {
    pub fn accepted(&self) -> bool {
        self.violations.is_empty()
    }

    /// The container breaks `rule`.
    pub fn refuses(&self, rule: &Rule) -> bool {
        self.violations.iter().any(|v| v.rule == rule.name)
    }

    /// The names of the broken rules, each once.
    pub fn names(&self) -> Vec<&'static str> {
        let mut names: Vec<&'static str> = Vec::new();
        for v in &self.violations {
            if !names.contains(&v.rule) {
                names.push(v.rule);
            }
        }
        names
    }
}

impl std::fmt::Display for Report {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for v in &self.violations {
            writeln!(f, "refused: {} (page {}): {}", v.rule, v.page, v.detail)?;
        }
        for n in &self.notes {
            writeln!(f, "note: {n}")?;
        }
        Ok(())
    }
}

/// The violation a reader's refusal names, or `unreadable`.
fn from_error(error: &str) -> Violation {
    let rule = error
        .strip_prefix('[')
        .and_then(|rest| rest.split_once(']'))
        .and_then(|(name, _)| rules::ALL.iter().find(|r| r.name == name))
        .copied()
        .unwrap_or(rules::UNREADABLE);
    Violation {
        rule: rule.name,
        page: rule.page,
        detail: error.to_string(),
    }
}

/// Check the container in `src`.
pub fn check(src: &dyn Source) -> Report {
    let mut report = Report::default();
    let c = match Container::open(src) {
        Ok(c) => c,
        Err(e) => {
            report.violations.push(from_error(&e));
            return report;
        }
    };
    let mut checker = Checker {
        c: &c,
        report,
        used: Blocks::new(),
        partial: Vec::new(),
    };
    checker.container();
    checker.report
}

/// The blocks one volume uses, as the checker counts them (S8, O35):
/// its superblock, its object map with every block the map names that is
/// not deleted, its trees, its file data, its snapshots. `partial` names
/// what of the volume the walk does not reach, and `report` what of its
/// rules the volume breaks (AW7's reader; card MC12c-w4).
pub struct VolumeBlocks {
    pub used: Blocks,
    pub partial: Vec<String>,
    pub report: Report,
}

/// Walk the volume `v` of `c` as [`check`] walks it, alone.
pub fn volume_blocks(c: &Container<'_>, v: &Volume) -> VolumeBlocks {
    let mut checker = Checker {
        c,
        report: Report::default(),
        used: Blocks::new(),
        partial: Vec::new(),
    };
    checker.used.add(v.addr, 1);
    checker.volume(v);
    VolumeBlocks {
        used: checker.used,
        partial: checker.partial,
        report: checker.report,
    }
}

struct Checker<'c, 's> {
    c: &'c Container<'s>,
    report: Report,
    /// The blocks the checker finds in use (S8).
    used: Blocks,
    /// What the checker does not reach the blocks of, which makes the
    /// bitmap check one way (O35).
    partial: Vec<String>,
}

/// A directory entry as the checker gathers it: its directory, its name
/// with the null character, its inode, its flags and its sibling
/// identifier.
type Drec = (u64, Vec<u8>, u64, u16, Option<u64>);

/// The names of the two attributes of a compressed file, each with its
/// null character (public: `sys/decmpfs.h` and `sys/xattr.h` of XNU).
const DECMPFS: &[u8] = b"com.apple.decmpfs\0";
const RESOURCE_FORK: &[u8] = b"com.apple.ResourceFork\0";
/// The largest decoded compressed file the checker judges: a limit of the
/// checker.
const MAX_DECODED: u64 = 1 << 32;

/// A file data hash of a stream: its logical address, its length in
/// bytes and the hash.
type DataHash = (u64, u64, Vec<u8>);
/// The file extents of each stream: (logical address, bytes, block).
type StreamExtents = BTreeMap<u64, Vec<(u64, u64, u64)>>;

/// The data streams of a volume as the checker gathers them from its
/// records.
#[derive(Default)]
struct Streams {
    /// stream -> its valid file extents (logical address, bytes, block).
    extents: BTreeMap<u64, Vec<(u64, u64, u64)>>,
    /// stream -> the refcnt of its dstream-id record.
    ids: BTreeMap<u64, u32>,
    /// (inode, stream, size, alloced) of each attribute in a stream.
    xattr: Vec<(u64, u64, u64, u64)>,
    /// stream -> its file data hashes (logical address, blocks, hash), in
    /// the tree's order.
    hashes: BTreeMap<u64, Vec<DataHash>>,
    /// inode -> the value of its embedded `com.apple.decmpfs` attribute.
    decmpfs: BTreeMap<u64, Vec<u8>>,
    /// stream -> (inode, size) of each `com.apple.ResourceFork` attribute
    /// in a stream.
    forks: BTreeMap<u64, (u64, u64)>,
    /// A file extent broke FILE_EXTENT: the streams are not judged.
    broken: bool,
}

/// The private directory's number and the mark of a group's system volume
/// (O22).
#[derive(Clone, Copy)]
struct Sentinel {
    private: u64,
    mark: u64,
}

fn show(name: &[u8]) -> String {
    String::from_utf8_lossy(name.strip_suffix(&[0]).unwrap_or(name)).into_owned()
}

/// What a tree check expects of a tree.
/// The order of the keys of a tree.
type KeyOrder = fn(&[u8], &[u8]) -> Ordering;

struct TreeSpec<'a> {
    what: String,
    subtype: Option<u32>,
    key_size: Option<u32>,
    val_size: Option<u32>,
    order: Option<KeyOrder>,
    strict: bool,
    hash: Option<HashType>,
    load: &'a Loader<'a>,
}

impl Checker<'_, '_> {
    fn refuse(&mut self, rule: &Rule, detail: impl Into<String>) {
        self.report.violations.push(Violation {
            rule: rule.name,
            page: rule.page,
            detail: detail.into(),
        });
    }

    fn error(&mut self, error: &str) {
        self.report.violations.push(from_error(error));
    }

    fn note(&mut self, note: impl Into<String>) {
        self.report.notes.push(note.into());
    }

    /// The header rules for an object found at `addr` that its place says
    /// is of `kind` and `storage`.
    fn object(
        &mut self,
        what: &str,
        addr: u64,
        bytes: &[u8],
        kind: u32,
        storage: Storage,
    ) -> Option<Header> {
        let header = match Header::read(bytes) {
            Ok(h) => h,
            Err(e) => {
                self.refuse(&rules::OBJECT_TYPE, format!("{what}: {e}"));
                return None;
            }
        };
        if header.kind() != kind {
            self.refuse(
                &rules::OBJECT_TYPE,
                format!(
                    "{what} at block {addr} is of type {:#x}, not {kind:#x}",
                    header.kind()
                ),
            );
        }
        match header.storage() {
            None => self.refuse(
                &rules::OBJECT_STORAGE,
                format!("{what} at block {addr} sets both OBJ_EPHEMERAL and OBJ_PHYSICAL"),
            ),
            Some(s) if s != storage => self.refuse(
                &rules::OBJECT_STORAGE,
                format!(
                    "{what} at block {addr} is {}, not {}",
                    s.name(),
                    storage.name()
                ),
            ),
            Some(_) => {}
        }
        if storage == Storage::Physical && header.oid != addr {
            self.refuse(
                &rules::PHYSICAL_OID,
                format!("{what} at block {addr} has the identifier {}", header.oid),
            );
        }
        self.xid(what, header.xid);
        if !object::checksum_ok(bytes) {
            self.refuse(&rules::OBJECT_CHECKSUM, format!("{what} at block {addr}"));
        }
        Some(header)
    }

    fn xid(&mut self, what: &str, xid: u64) {
        if xid == 0 || xid >= self.c.sb.next_xid {
            self.refuse(
                &rules::XID_VALID,
                format!(
                    "{what}: transaction {xid}, nx_next_xid {}",
                    self.c.sb.next_xid
                ),
            );
        }
    }

    fn oid(&mut self, what: &str, oid: u64) {
        if oid != object::OID_NX_SUPERBLOCK
            && (oid < object::OID_RESERVED_COUNT || oid >= self.c.sb.next_oid)
        {
            self.refuse(
                &rules::OID_RESERVED,
                format!(
                    "{what}: identifier {oid}, nx_next_oid {}",
                    self.c.sb.next_oid
                ),
            );
        }
    }

    fn container(&mut self) {
        let c = self.c;
        let sb = &c.sb;
        let bs = u64::from(c.block_size);
        for skipped in &c.passed_over {
            self.note(format!("passed over a newer checkpoint: {skipped}"));
        }
        let size = u128::from(sb.block_count) * u128::from(bs);
        if size < u128::from(container::NX_MINIMUM_CONTAINER_SIZE) {
            self.refuse(&rules::CONTAINER_SIZE, format!("{size} bytes"));
        }
        if sb.block_size != c.block_size {
            self.refuse(
                &rules::BLOCK_SIZE,
                format!(
                    "the checkpoint names {} bytes, block zero {}",
                    sb.block_size, c.block_size
                ),
            );
        }
        for (what, s) in [("block zero", &c.zero), ("the checkpoint superblock", sb)] {
            if s.header.oid != object::OID_NX_SUPERBLOCK {
                self.refuse(
                    &rules::OBJECT_STORAGE,
                    format!("{what} has the identifier {}", s.header.oid),
                );
            }
            if s.header.storage() != Some(Storage::Ephemeral) {
                self.refuse(
                    &rules::OBJECT_STORAGE,
                    format!("{what} is not marked ephemeral"),
                );
            }
            if s.header.subtype != 0 {
                self.refuse(
                    &rules::OBJECT_TYPE,
                    format!("{what} has the subtype {:#x}", s.header.subtype),
                );
            }
        }
        if sb.header.xid == 0 || sb.header.xid >= sb.next_xid {
            self.refuse(
                &rules::XID_VALID,
                format!(
                    "the checkpoint's transaction {}, nx_next_xid {}",
                    sb.header.xid, sb.next_xid
                ),
            );
        }
        if sb.incompatible_features & !NX_SUPPORTED_INCOMPAT_MASK != 0 {
            self.refuse(
                &rules::NX_INCOMPATIBLE,
                format!("{:#x}", sb.incompatible_features),
            );
        }
        if sb.test_type != 0 || sb.test_oid != 0 {
            self.refuse(
                &rules::NX_TEST_FIELDS,
                format!("nx_test_type {}, nx_test_oid {}", sb.test_type, sb.test_oid),
            );
        }
        let wanted = size
            .div_ceil(512 << 20)
            .min(container::NX_MAX_FILE_SYSTEMS as u128);
        if u128::from(sb.max_file_systems) != wanted {
            self.refuse(
                &rules::NX_MAX_FILE_SYSTEMS,
                format!(
                    "{} for a container of {size} bytes, which asks {wanted}",
                    sb.max_file_systems
                ),
            );
        }
        let volumes_named = sb.fs_oid.iter().any(|o| *o != 0);
        if sb.flags & NX_CRYPTO_SW != 0 && !volumes_named {
            self.refuse(&rules::NX_CRYPTO_SW, "set on a container with no volumes");
        }
        for m in c.mappings().copied().collect::<Vec<_>>() {
            self.oid(&format!("ephemeral object at block {}", m.paddr), m.oid);
            if let Ok(bytes) = c.bytes(m.paddr, u64::from(m.size))
                && let Ok(h) = Header::read(&bytes)
            {
                self.xid(&format!("ephemeral object {}", m.oid), h.xid);
            }
        }
        // The space manager and the reaper (S1 to S18).
        let spaceman = self.ephemeral(
            "the space manager",
            sb.spaceman_oid,
            object::OBJECT_TYPE_SPACEMAN,
            &rules::SPACEMAN,
        );
        let reaper = self.ephemeral(
            "the reaper",
            sb.reaper_oid,
            object::OBJECT_TYPE_NX_REAPER,
            &rules::REAPER,
        );
        self.used.add(0, 1);
        self.used.add(sb.xp_desc_base, u64::from(sb.desc_count()));
        self.used
            .add(sb.xp_data_base, u64::from(sb.xp_data_blocks & 0x7fff_ffff));
        let space = spaceman.as_deref().and_then(|b| self.spaceman(b));
        if let Some(r) = &reaper {
            self.reaper(r);
        }
        self.unreached();
        let min_blocks = if size > 128 << 20 {
            Some(8u64)
        } else {
            spaceman.map(|bytes| u64::from(u16_at(&bytes, 264)))
        };
        if let Some(min_blocks) = min_blocks {
            let want = (min_blocks << 32) | (4 << 16) | 1;
            if sb.ephemeral_info[0] != want {
                self.refuse(
                    &rules::NX_EPHEMERAL_INFO,
                    format!("{:#x}, not {want:#x}", sb.ephemeral_info[0]),
                );
            }
        }
        if sb.efi_jumpstart != 0 {
            self.jumpstart(sb.efi_jumpstart);
        }
        match c.omap(sb.omap_oid) {
            Ok(omap) => {
                self.omap("the container's object map", &omap, true);
            }
            Err(e) => self.error(&e),
        }
        match volume::volumes(c) {
            Ok(volumes) => {
                for v in volumes {
                    match v {
                        Ok(v) => self.volume(&v),
                        Err(e) => self.error(&e),
                    }
                }
            }
            Err(e) => self.error(&e),
        }
        if let Some(space) = space {
            self.allocation(&space);
        }
    }

    /// An ephemeral object of the checkpoint; its bytes when found.
    fn ephemeral(&mut self, what: &str, oid: u64, kind: u32, rule: &Rule) -> Option<Vec<u8>> {
        match self.c.ephemeral(oid) {
            Ok((addr, bytes)) => {
                let header = Header::read(&bytes).ok()?;
                if header.kind() != kind {
                    self.refuse(
                        rule,
                        format!("{what} at block {addr} is of type {:#x}", header.kind()),
                    );
                    return None;
                }
                Some(bytes)
            }
            Err(e) => {
                self.refuse(rule, format!("{what}: {e}"));
                None
            }
        }
    }

    fn jumpstart(&mut self, addr: u64) {
        let Ok(bytes) = self.c.block(addr) else {
            self.refuse(
                &rules::EFI_JUMPSTART,
                format!("block {addr} cannot be read"),
            );
            return;
        };
        self.used.add(addr, 1);
        self.object(
            "the EFI jumpstart",
            addr,
            &bytes,
            object::OBJECT_TYPE_EFI_JUMPSTART,
            Storage::Physical,
        );
        let magic = u32_at(&bytes, 32);
        let version = u32_at(&bytes, 36);
        let file_len = u64::from(u32_at(&bytes, 40));
        let n = u32_at(&bytes, 44) as usize;
        if magic != u32::from_le_bytes(*b"JSDR") || version != 1 {
            self.refuse(
                &rules::EFI_JUMPSTART,
                format!("magic {magic:#x}, version {version}"),
            );
            return;
        }
        const EXTENTS_AT: usize = 48 + 128;
        if EXTENTS_AT + n.saturating_mul(16) > bytes.len() {
            self.refuse(
                &rules::EFI_JUMPSTART,
                format!("{n} extents do not fit the block"),
            );
            return;
        }
        let mut blocks = 0u64;
        for i in 0..n {
            let start = u64_at(&bytes, EXTENTS_AT + 16 * i);
            let count = u64_at(&bytes, EXTENTS_AT + 16 * i + 8);
            if start
                .checked_add(count)
                .is_none_or(|end| end > self.c.sb.block_count)
            {
                self.refuse(
                    &rules::EFI_JUMPSTART,
                    format!("extent {i} leaves the container"),
                );
            }
            self.used.add(start, count);
            blocks = blocks.saturating_add(count);
        }
        if blocks.saturating_mul(u64::from(self.c.block_size)) < file_len {
            self.refuse(
                &rules::EFI_JUMPSTART,
                format!("{blocks} blocks do not hold a driver of {file_len} bytes"),
            );
        }
    }

    /// Check a tree; its leaf entries, in order, when it could be walked.
    fn tree(&mut self, spec: &TreeSpec<'_>, root_addr: u64, root: Vec<u8>) -> Option<Vec<Entry>> {
        let c = self.c;
        let next_xid = c.sb.next_xid;
        let mut found: Vec<(Rule, String)> = Vec::new();
        let mut leaves: Vec<Entry> = Vec::new();
        let mut nodes = 0u64;
        let mut longest = (0usize, 0usize);
        let info: Info = match btree::Node::parse(root.clone()).and_then(|n| btree::root_info(&n)) {
            Ok(info) => info,
            Err(e) => {
                self.refuse(&rules::BTREE_NODE_TYPE, format!("{}: {e}", spec.what));
                return None;
            }
        };
        let tree_storage = match (
            info.flags & btree::BTREE_EPHEMERAL != 0,
            info.flags & btree::BTREE_PHYSICAL != 0,
        ) {
            (true, true) => {
                found.push((
                    rules::BTREE_STORAGE,
                    "both BTREE_EPHEMERAL and BTREE_PHYSICAL".into(),
                ));
                None
            }
            (true, false) => Some(Storage::Ephemeral),
            (false, true) => Some(Storage::Physical),
            (false, false) => Some(Storage::Virtual),
        };
        if info.flags & btree::BTREE_NONPERSISTENT != 0 {
            found.push((rules::BTREE_STORAGE, "BTREE_NONPERSISTENT on disk".into()));
        }
        if let Some(k) = spec.key_size
            && info.key_size != k
        {
            found.push((
                rules::OMAP_TREE,
                format!("key size {}, not {k}", info.key_size),
            ));
        }
        if let Some(v) = spec.val_size
            && info.val_size != v
        {
            found.push((
                rules::OMAP_TREE,
                format!("value size {}, not {v}", info.val_size),
            ));
        }
        let noheader = info.flags & btree::BTREE_NOHEADER != 0;
        let hashed = info.flags & btree::BTREE_HASHED != 0;
        let mut physical: Vec<u64> = Vec::new();
        let walked = btree::walk(root_addr, root, spec.load, &mut |visit| {
            let node = visit.node;
            let at = visit.addr;
            nodes += 1;
            if tree_storage == Some(Storage::Physical) {
                physical.push(at);
            }
            let leaf = node.level == 0;
            if node.bytes.len() != info.node_size as usize {
                found.push((
                    rules::BTREE_NODE_SIZE,
                    format!(
                        "the node at {at} is {} bytes, bt_node_size {}",
                        node.bytes.len(),
                        info.node_size
                    ),
                ));
            }
            let is_root = visit.parent.is_none();
            if node.is_root() != is_root || node.is_leaf() != leaf {
                found.push((
                    rules::BTREE_NODE_TYPE,
                    format!(
                        "the node at {at}: flags {:#x}, level {}",
                        node.flags, node.level
                    ),
                ));
            }
            if let Some(link) = visit.parent
                && node.level + 1 != link.parent_level
            {
                found.push((
                    rules::BTREE_LEVEL,
                    format!(
                        "the node at {at} is of level {} under level {}",
                        node.level, link.parent_level
                    ),
                ));
            }
            if node.flags & btree::BTNODE_CHECK_KOFF_INVAL != 0 {
                found.push((rules::BTREE_TRANSIENT, format!("the node at {at}")));
            }
            let node_noheader = node.flags & btree::BTNODE_NOHEADER != 0;
            if node_noheader != noheader {
                found.push((rules::BTREE_NOHEADER, format!("the node at {at}: BTNODE_NOHEADER {node_noheader}, BTREE_NOHEADER {noheader}")));
            }
            match node.header {
                None => {
                    if node.bytes[..object::HEADER_LEN].iter().any(|b| *b != 0) {
                        found.push((
                            rules::BTREE_NOHEADER,
                            format!("the node at {at} has no header and a nonzero btn_o"),
                        ));
                    }
                }
                Some(h) => {
                    let kind = if is_root {
                        object::OBJECT_TYPE_BTREE
                    } else {
                        object::OBJECT_TYPE_BTREE_NODE
                    };
                    if h.kind() != kind {
                        found.push((
                            rules::BTREE_NODE_TYPE,
                            format!("the node at {at} is of type {:#x}", h.kind()),
                        ));
                    }
                    if let Some(s) = spec.subtype
                        && h.subtype != s
                    {
                        let rule = if s == object::OBJECT_TYPE_FSTREE {
                            rules::FS_TREE
                        } else if s == object::OBJECT_TYPE_FEXT_TREE {
                            rules::FEXT_TREE
                        } else {
                            rules::BTREE_SUBTYPE
                        };
                        found.push((
                            rule,
                            format!(
                                "the node at {at} has the subtype {:#x}, not {s:#x}",
                                h.subtype
                            ),
                        ));
                    }
                    if let Some(link) = visit.parent
                        && let Some(ps) = link.parent_subtype
                        && ps != h.subtype
                    {
                        found.push((
                            rules::BTREE_SUBTYPE,
                            format!(
                                "the node at {at} has the subtype {:#x} under {ps:#x}",
                                h.subtype
                            ),
                        ));
                    }
                    match (h.storage(), tree_storage) {
                        (None, _) => found.push((
                            rules::OBJECT_STORAGE,
                            format!("the node at {at} sets both storage flags"),
                        )),
                        (Some(s), Some(t)) if !is_root && s != t => found.push((
                            rules::BTREE_STORAGE,
                            format!("the node at {at} is {}, the tree {}", s.name(), t.name()),
                        )),
                        _ => {}
                    }
                    if h.storage() == Some(Storage::Physical) && h.oid != at {
                        found.push((
                            rules::PHYSICAL_OID,
                            format!("the node at {at} has the identifier {}", h.oid),
                        ));
                    }
                    if h.xid == 0 || h.xid >= next_xid {
                        found.push((
                            rules::XID_VALID,
                            format!("the node at {at}: transaction {}", h.xid),
                        ));
                    }
                    if !object::checksum_ok(&node.bytes) {
                        found.push((rules::OBJECT_CHECKSUM, format!("the node at {at}")));
                    }
                }
            }
            let node_hashed = node.flags & btree::BTNODE_HASHED != 0;
            if (!leaf && node_hashed != hashed) || (node_hashed && !hashed) {
                found.push((
                    rules::BTREE_HASHED,
                    format!("the node at {at}: BTNODE_HASHED {node_hashed}, BTREE_HASHED {hashed}"),
                ));
            }
            let fixed = node.flags & btree::BTNODE_FIXED_KV_SIZE != 0;
            if fixed && (info.key_size == 0 || (leaf && info.val_size == 0)) {
                found.push((
                    rules::BTREE_FIXED,
                    format!("the node at {at} is fixed in a tree of variable sizes"),
                ));
            }
            if !fixed && leaf && info.key_size != 0 && info.val_size != 0 {
                found.push((
                    rules::BTREE_FIXED,
                    format!("the leaf at {at} is not fixed in a tree of fixed sizes"),
                ));
            }
            let free_start = node.key_start() + usize::from(node.free.off);
            let free_end = free_start + usize::from(node.free.len);
            if free_end > node.value_end() {
                found.push((
                    rules::BTREE_AREAS,
                    format!(
                        "the node at {at}: the free space ends at {free_end}, past the value area"
                    ),
                ));
            }
            for (i, e) in visit.entries.iter().enumerate() {
                if e.key_at + e.key.len() > free_start {
                    found.push((
                        rules::BTREE_AREAS,
                        format!("the node at {at}, entry {i}: its key overlaps the free space"),
                    ));
                }
                match e.value_at {
                    None => {
                        if info.flags & btree::BTREE_ALLOW_GHOSTS == 0 {
                            found
                                .push((rules::BTREE_GHOST, format!("the node at {at}, entry {i}")));
                        }
                    }
                    Some(v) if v < free_end => {
                        found.push((
                            rules::BTREE_AREAS,
                            format!(
                                "the node at {at}, entry {i}: its value overlaps the free space"
                            ),
                        ));
                    }
                    Some(_) => {}
                }
                if let Some(order) = spec.order {
                    if i > 0 {
                        let o = order(&visit.entries[i - 1].key, &e.key);
                        if o == Ordering::Greater || (spec.strict && o == Ordering::Equal) {
                            found.push((
                                rules::BTREE_ORDER,
                                format!("the node at {at}: entry {i} is out of order"),
                            ));
                        }
                    }
                    if let Some(link) = visit.parent {
                        let below = order(&e.key, &link.lower) == Ordering::Less;
                        let above = link.upper.as_ref().is_some_and(|u| {
                            let o = order(&e.key, u);
                            o == Ordering::Greater || (spec.strict && o == Ordering::Equal)
                        });
                        if below || above {
                            found.push((
                                rules::BTREE_ORDER,
                                format!(
                                    "the node at {at}: entry {i} is outside its parent's range"
                                ),
                            ));
                        }
                    }
                }
                if leaf {
                    longest.0 = longest.0.max(e.key.len());
                    longest.1 = longest.1.max(e.value.as_ref().map_or(0, Vec::len));
                }
            }
            if let (Some(link), Some(t)) = (visit.parent, spec.hash)
                && let Some(stored) = &link.hash
            {
                let want = t.digest(&node.bytes);
                if stored.len() < want.len() || stored[..want.len()] != want[..] {
                    found.push((rules::NODE_HASH, format!("the node at {at}")));
                }
            }
            if leaf {
                leaves.extend(visit.entries.iter().cloned());
            }
            Ok(())
        });
        let node_blocks = u64::from(info.node_size)
            .div_ceil(u64::from(c.block_size))
            .max(1);
        for at in physical {
            self.used.add(at, node_blocks);
        }
        if let Err(e) = &walked {
            let v = from_error(e);
            if v.rule == rules::UNREADABLE.name {
                found.push((rules::BTREE_ORDER, format!("{}: {e}", spec.what)));
            } else {
                self.report.violations.push(v);
            }
        }
        if let Some(order) = spec.order {
            for pair in leaves.windows(2) {
                let o = order(&pair[0].key, &pair[1].key);
                if o == Ordering::Greater || (spec.strict && o == Ordering::Equal) {
                    found.push((
                        rules::BTREE_ORDER,
                        "two leaf keys out of order across nodes".into(),
                    ));
                    break;
                }
            }
        }
        if walked.is_ok() {
            if info.key_count != leaves.len() as u64 || info.node_count != nodes {
                found.push((
                    rules::BTREE_COUNTS,
                    format!("bt_key_count {} and bt_node_count {}, the tree has {} keys in {nodes} nodes", info.key_count, info.node_count, leaves.len()),
                ));
            }
            if (info.longest_key as usize) < longest.0 || (info.longest_val as usize) < longest.1 {
                found.push((
                    rules::BTREE_COUNTS,
                    format!(
                        "bt_longest_key {} and bt_longest_val {}, the tree holds {} and {}",
                        info.longest_key, info.longest_val, longest.0, longest.1
                    ),
                ));
            }
        }
        for (rule, detail) in found {
            self.refuse(&rule, format!("{}: {detail}", spec.what));
        }
        walked.ok().map(|_| leaves)
    }

    /// Check an object map; the transactions of its snapshot tree, or
    /// `None` when it has one the checker could not walk.
    fn omap(&mut self, what: &str, omap: &Omap, container: bool) -> Option<Vec<u64>> {
        let c = self.c;
        let bs = u64::from(c.block_size);
        let Ok(bytes) = c.block(omap.addr) else {
            return None;
        };
        self.used.add(omap.addr, 1);
        let has_snapshots =
            omap.snap_count != 0 || omap.snapshot_tree_oid != 0 || omap.most_recent_snap != 0;
        let snapshots = if container && has_snapshots {
            // The container's object map does not support snapshots
            // (OMAP_MANUALLY_MANAGED, page 49).
            self.refuse(
                &rules::OMAP_SNAPSHOT,
                format!(
                    "{what}: om_snap_count {}, om_snapshot_tree_oid {}",
                    omap.snap_count, omap.snapshot_tree_oid
                ),
            );
            None
        } else if omap.snapshot_tree_oid != 0 {
            self.omap_snapshots(what, omap)
        } else if has_snapshots {
            self.refuse(
                &rules::OMAP_SNAPSHOT,
                format!(
                    "{what}: om_snap_count {} and om_most_recent_snap {} with no snapshot tree",
                    omap.snap_count, omap.most_recent_snap
                ),
            );
            Some(Vec::new())
        } else {
            Some(Vec::new())
        };
        if snapshots.is_none() && has_snapshots {
            self.partial
                .push(format!("{what} has snapshots the checker could not walk"));
        }
        self.object(
            what,
            omap.addr,
            &bytes,
            object::OBJECT_TYPE_OMAP,
            Storage::Physical,
        );
        if omap.flags & !OMAP_VALID_FLAGS != 0
            || (omap.flags & OMAP_MANUALLY_MANAGED != 0) != container
        {
            self.refuse(
                &rules::OMAP_OBJECT,
                format!("{what}: flags {:#x}", omap.flags),
            );
        }
        let storage = Storage::of(omap.tree_type).unwrap_or(Storage::Physical);
        let root = match c.tree_root(omap.tree_oid, storage, None) {
            Ok(r) => r,
            Err(e) => {
                self.error(&e);
                return snapshots;
            }
        };
        let load = c.loader(storage, None, Container::node_size(&root.1));
        let spec = TreeSpec {
            what: format!("{what}'s tree"),
            subtype: Some(object::OBJECT_TYPE_OMAP),
            key_size: Some(16),
            val_size: Some(16),
            order: Some(container::omap_key_order),
            strict: true,
            hash: None,
            load: &*load,
        };
        let Some(leaves) = self.tree(&spec, root.0, root.1) else {
            return snapshots;
        };
        for e in leaves {
            let (oid, xid) = (u64_at(&e.key, 0), u64_at(&e.key, 8));
            let Some(v) = e.value else { continue };
            let (flags, size, paddr) = (u32_at(&v, 0), u32_at(&v, 4), u64_at(&v, 8));
            let place = format!("{what}, object {oid} at transaction {xid}");
            self.xid(&place, xid);
            self.oid(&place, oid);
            let blocks = u64::from(size) / bs;
            if !u64::from(size).is_multiple_of(bs)
                || blocks == 0
                || flags & !OMAP_VAL_DEFINED != 0
                || paddr
                    .checked_add(blocks)
                    .is_none_or(|end| end > c.sb.block_count)
            {
                self.refuse(
                    &rules::OMAP_ENTRY,
                    format!("{place}: flags {flags:#x}, size {size}, block {paddr}"),
                );
                continue;
            }
            if flags & container::OMAP_VAL_DELETED == 0 {
                self.used.add(paddr, blocks);
            }
            if flags & (container::OMAP_VAL_NOHEADER | container::OMAP_VAL_DELETED | 0x4) != 0 {
                continue;
            }
            let Ok(target) = c.bytes(paddr, u64::from(size)) else {
                continue;
            };
            // A node of a tree without headers has a zero header and is
            // judged by its tree (page 133).
            if btree::Node::parse(target.clone()).is_ok_and(|n| n.header.is_none()) {
                continue;
            }
            let Ok(h) = Header::read(&target) else {
                continue;
            };
            if h.oid != oid || h.storage() != Some(Storage::Virtual) {
                self.refuse(
                    &rules::OMAP_TARGET,
                    format!(
                        "{place}: block {paddr} holds object {} of storage {:?}",
                        h.oid,
                        h.storage()
                    ),
                );
            } else if !object::checksum_ok(&target) {
                self.refuse(&rules::OBJECT_CHECKSUM, format!("{place}: block {paddr}"));
            }
        }
        snapshots
    }

    fn volume(&mut self, v: &Volume) {
        let c = self.c;
        let sb = &v.sb;
        let what = format!("volume {} ({})", v.index, sb.volname);
        if let Ok(bytes) = c.bytes(v.addr, u64::from(c.block_size)) {
            // apfs_er_state_oid (page 59): encryption rolling, whose
            // blocks the checker does not reach.
            if u64_at(&bytes, 976) != 0 {
                self.partial
                    .push(format!("{what} is rolling its encryption"));
            }
            self.object(
                &what,
                v.addr,
                &bytes,
                object::OBJECT_TYPE_FS,
                Storage::Virtual,
            );
        }
        self.oid(&what, v.oid);
        if sb.fs_index as usize != v.index {
            self.refuse(
                &rules::APFS_FS_INDEX,
                format!("{what}: apfs_fs_index {}", sb.fs_index),
            );
        }
        if sb.incompatible_features & !volume::APFS_INCOMPAT_KNOWN != 0 {
            self.refuse(
                &rules::APFS_INCOMPATIBLE,
                format!("{what}: {:#x}", sb.incompatible_features),
            );
        }
        if sb.features & volume::APFS_FEATURE_DEFRAG_PRERELEASE != 0 {
            self.refuse(&rules::APFS_DEFRAG_PRERELEASE, what.clone());
        }
        if sb.fs_flags & !volume::APFS_FS_FLAGS_KNOWN != 0 {
            self.refuse(&rules::APFS_FS_FLAGS, format!("{what}: {:#x}", sb.fs_flags));
        }
        let r = sb.role;
        let role_ok = r == 0
            || (r < 1 << volume::APFS_VOLUME_ENUM_SHIFT && r.is_power_of_two() && r <= 0x20)
            || (r & 0x3f == 0 && (1..=11).contains(&(r >> volume::APFS_VOLUME_ENUM_SHIFT)));
        if !role_ok {
            self.refuse(&rules::APFS_ROLE, format!("{what}: role {r:#x}"));
        }
        // Page 59 asks the converse too; Apple's unsealed and sealed
        // system volumes set the flag with no group (O23).
        let group = sb.volume_group_id != [0; 16];
        if group && sb.features & volume::APFS_FEATURE_VOLGRP_SYSTEM_INO_SPACE == 0 {
            self.refuse(&rules::VOLUME_GROUP, what.clone());
        }
        let sealed = sb.sealed();
        if !sealed && (sb.integrity_meta_oid != 0 || sb.fext_tree_oid != 0) {
            self.refuse(&rules::SEALED_FIELDS, what.clone());
        }
        let omap_snapshots = self.omap(&format!("{what}'s object map"), &v.omap, false);
        let integrity = if sealed && sb.integrity_meta_oid != 0 {
            match v.integrity(c) {
                Ok(i) => {
                    self.integrity(&what, &i);
                    Some(i)
                }
                Err(e) => {
                    self.error(&e);
                    None
                }
            }
        } else {
            None
        };
        let hash = integrity.as_ref().and_then(|i| HashType::of(i.hash_type));
        let root = match v.fs_root(c) {
            Ok(r) => r,
            Err(e) => {
                self.error(&e);
                return;
            }
        };
        let root_info = btree::Node::parse(root.1.clone()).ok().and_then(|n| n.info);
        if sealed {
            let tree_flags = root_info.map_or(0, |i| i.flags);
            // Page 150 asks the system role; Apple's cryptex volumes are
            // sealed with no role (O24).
            if (sb.role != volume::APFS_VOL_ROLE_SYSTEM && sb.role != 0)
                || sb.integrity_meta_oid == 0
                || sb.fext_tree_oid == 0
                || tree_flags & (btree::BTREE_HASHED | btree::BTREE_NOHEADER)
                    != btree::BTREE_HASHED | btree::BTREE_NOHEADER
            {
                self.refuse(&rules::SEALED_VOLUME, what.clone());
            }
            if let (Some(t), Some(i)) = (hash, &integrity)
                && let Some(stored) = &i.root_hash
            {
                let same = t.digest(&root.1) == *stored;
                self.note(format!(
                    "{what}: the root hash {} the hash of the root node (O8)",
                    if same { "is" } else { "is not" }
                ));
            }
        }
        let load = v.fs_loader(c, &root.1);
        let spec = TreeSpec {
            what: format!("{what}'s file-system tree"),
            subtype: Some(object::OBJECT_TYPE_FSTREE),
            key_size: None,
            val_size: None,
            order: Some(volume::fs_key_order(v.sb.hashed_names())),
            strict: false,
            hash,
            load: &*load,
        };
        let streams = self
            .tree(&spec, root.0, root.1)
            .map(|leaves| self.records(v, &what, &leaves, hash));
        if sb.fext_tree_oid != 0 {
            // A file extent tree with a refused extent is not judged
            // against the hashes.
            if let (Some(extents), true, Some(t), Some(streams)) =
                (self.fext(v, &what), sealed, hash, streams.as_ref())
            {
                self.data_hashes(&what, t, &extents, streams);
            }
        }
        self.extent_refs(v, &what, streams.as_ref());
        self.snapshots(v, &what, omap_snapshots.as_deref());
    }

    fn integrity(&mut self, what: &str, i: &volume::Integrity) {
        if let Ok(bytes) = self.c.bytes(i.addr, u64::from(self.c.block_size)) {
            self.object(
                &format!("{what}'s integrity metadata"),
                i.addr,
                &bytes,
                object::OBJECT_TYPE_INTEGRITY_META,
                Storage::Virtual,
            );
        }
        let broken = i.flags & volume::APFS_SEAL_BROKEN != 0;
        if !(1..=2).contains(&i.version)
            || HashType::of(i.hash_type).is_none()
            || i.root_hash.is_none()
            || broken != (i.broken_xid != 0)
        {
            self.refuse(
                &rules::INTEGRITY_META,
                format!(
                    "{what}: version {}, hash type {}, root hash at {}, flags {:#x}, broken at {}",
                    i.version, i.hash_type, i.root_hash_offset, i.flags, i.broken_xid
                ),
            );
        }
        if broken {
            self.note(format!(
                "{what}: the seal was broken at transaction {}",
                i.broken_xid
            ));
        }
    }

    /// The file data hashes of a sealed volume against the data (pages 156
    /// and 157; O9): of each stream of the file extent tree, the records
    /// from logical address zero with no gap, to the end of its extents,
    /// each the hash of the whole blocks of its range. A compressed file's
    /// resource fork stream is judged against its decoded data
    /// ([`rules::FILE_DATA_HASH`]).
    fn data_hashes(
        &mut self,
        what: &str,
        hash: HashType,
        extents: &BTreeMap<u64, Vec<(u64, u64, u64)>>,
        streams: &Streams,
    ) {
        let c = self.c;
        let bs = u64::from(c.block_size);
        let hashes = &streams.hashes;
        if let Some(id) = hashes.keys().find(|id| !extents.contains_key(id)) {
            self.refuse(
                &rules::FILE_DATA_HASH,
                format!("{what}: stream {id} has file data hashes and no file extent"),
            );
        }
        for (id, ext) in extents {
            // The decoded data of a compressed file's resource fork, read
            // through its extents, or why it cannot be decoded.
            let decoded = streams.forks.get(id).and_then(|(inode, size)| {
                let attr = streams.decmpfs.get(inode)?;
                let mut fork = Vec::new();
                for (l, n, phys) in ext {
                    if *l >= *size {
                        break;
                    }
                    // In pieces of whole blocks the reader reads at once.
                    let blocks = (*n).min((size - l).next_multiple_of(bs)) / bs;
                    let piece = (super::container::MAX_OBJECT / bs).max(1);
                    let mut done = 0;
                    while done < blocks {
                        let k = piece.min(blocks - done);
                        match c.bytes(phys + done, k * bs) {
                            Ok(bytes) => fork.extend(bytes),
                            Err(e) => return Some(Err(e)),
                        }
                        done += k;
                    }
                }
                fork.truncate(*size as usize);
                Some(super::write::content::decompressed(
                    attr,
                    Some(&fork),
                    MAX_DECODED,
                ))
            });
            let decoded = match decoded {
                Some(Err(e)) => {
                    self.refuse(
                        &rules::FILE_DATA_HASH,
                        format!("{what}: stream {id}, a compressed file's resource fork: {e}"),
                    );
                    continue;
                }
                Some(Ok(data)) => Some(data),
                None => None,
            };
            let end = match &decoded {
                Some(data) => Some((data.len() as u64).next_multiple_of(bs)).filter(|e| *e > 0),
                None => ext.iter().map(|(logical, len, _)| logical + len).max(),
            };
            let mut at = 0u64;
            let mut bad = None;
            for (logical, blocks, stored) in hashes.get(id).map_or(&[][..], Vec::as_slice) {
                if *logical != at || *blocks == 0 {
                    bad = Some(format!(
                        "a hash of {blocks} blocks at {logical}, after the one that ends at {at}"
                    ));
                    break;
                }
                // The blocks of the range, through the extents, or of the
                // decoded data padded with zeros.
                let to = at + blocks * bs;
                let mut data = Vec::with_capacity((blocks * bs) as usize);
                if let Some(plain) = &decoded {
                    let from = (at as usize).min(plain.len());
                    data.extend(&plain[from..(to as usize).min(plain.len())]);
                    if to <= end.unwrap_or(0) {
                        data.resize((blocks * bs) as usize, 0);
                        at = to;
                    }
                } else {
                    while at < to {
                        let Some((l, n, phys)) =
                            ext.iter().find(|(l, n, _)| *l <= at && at < l + n)
                        else {
                            break;
                        };
                        let take = (l + n).min(to) - at;
                        match c.bytes(phys + (at - l) / bs, take) {
                            Ok(bytes) => data.extend(bytes),
                            Err(_) => break,
                        }
                        at += take;
                    }
                }
                if at != to {
                    bad = Some(format!(
                        "a hash of {blocks} blocks at {logical} over blocks no extent holds"
                    ));
                    break;
                }
                if hash.digest(&data) != *stored {
                    bad = Some(format!(
                        "the hash of {blocks} blocks at {logical} is not the hash of the data"
                    ));
                    break;
                }
            }
            if bad.is_none() && at != end.unwrap_or(0) {
                bad = Some(format!(
                    "its hashes end at {at}, its file extents at {}",
                    end.unwrap_or(0)
                ));
            }
            if let Some(why) = bad {
                self.refuse(
                    &rules::FILE_DATA_HASH,
                    format!("{what}: stream {id}: {why}"),
                );
            }
        }
    }

    /// The file extent tree: its extents by stream (logical address,
    /// bytes, block), or `None` when the tree or one of its extents is
    /// refused.
    fn fext(&mut self, v: &Volume, what: &str) -> Option<StreamExtents> {
        let mut found: BTreeMap<u64, Vec<(u64, u64, u64)>> = BTreeMap::new();
        let mut whole = true;
        let c = self.c;
        let bs = u64::from(c.block_size);
        let storage = Storage::of(v.sb.fext_tree_type).unwrap_or(Storage::Physical);
        let omap = (storage == Storage::Virtual).then_some(&v.omap);
        let (addr, bytes) = match c.tree_root(v.sb.fext_tree_oid, storage, omap) {
            Ok(r) => r,
            Err(e) => {
                self.error(&e);
                return None;
            }
        };
        let load = c.loader(storage, omap, Container::node_size(&bytes));
        let spec = TreeSpec {
            what: format!("{what}'s file extent tree"),
            subtype: Some(object::OBJECT_TYPE_FEXT_TREE),
            key_size: None,
            val_size: None,
            // The stream and the logical address, each as a number: the
            // order of Apple's sealed volume, and the one the 13.5 driver
            // finds an extent by (card MC12d, stop S12).
            order: Some(volume::fext_key_order),
            strict: false,
            hash: None,
            load: &*load,
        };
        let leaves = self.tree(&spec, addr, bytes)?;
        for e in leaves {
            let stream = u64_at(&e.key, 0);
            let logical = u64_at(&e.key, 8);
            let Some(val) = e.value.filter(|v| v.len() >= 16 && e.key.len() >= 16) else {
                self.refuse(
                    &rules::FEXT_TREE,
                    format!(
                        "{what}: a record of {} and {:?} bytes",
                        e.key.len(),
                        None::<usize>
                    ),
                );
                whole = false;
                continue;
            };
            let len = u64_at(&val, 0) & volume::J_FILE_EXTENT_LEN_MASK;
            let phys = u64_at(&val, 8);
            if !len.is_multiple_of(bs)
                || phys
                    .checked_add(len / bs)
                    .is_none_or(|end| end > c.sb.block_count)
            {
                self.refuse(
                    &rules::FEXT_TREE,
                    format!("{what}: an extent of {len} bytes at block {phys}"),
                );
                whole = false;
            } else if phys != 0 {
                self.used.add(phys, len / bs);
                found.entry(stream).or_default().push((logical, len, phys));
            }
        }
        whole.then_some(found)
    }

    fn records(
        &mut self,
        v: &Volume,
        what: &str,
        leaves: &[Entry],
        hash: Option<HashType>,
    ) -> Streams {
        let c = self.c;
        let sb = &v.sb;
        let bs = u64::from(c.block_size);
        let group = sb.features & volume::APFS_FEATURE_VOLGRP_SYSTEM_INO_SPACE != 0;
        let mark = if group && sb.role == volume::APFS_VOL_ROLE_SYSTEM {
            volume::UNIFIED_ID_SPACE_MARK
        } else {
            0
        };
        let case_insensitive = sb.case_insensitive();
        let hashed = sb.hashed_names();
        let mut inodes: BTreeMap<u64, Inode> = BTreeMap::new();
        // (parent, name, file_id, flags, sibling identifier)
        let mut drecs: Vec<Drec> = Vec::new();
        // (inode, sibling identifier) -> (parent, name)
        let mut sibling_links: BTreeMap<(u64, u64), (u64, Vec<u8>)> = BTreeMap::new();
        // sibling identifier -> file
        let mut sibling_maps: BTreeMap<u64, u64> = BTreeMap::new();
        // stats identifier -> (num_children, total_size)
        let mut dir_stats: BTreeMap<u64, (u64, u64)> = BTreeMap::new();
        let mut xattr_names: HashSet<(u64, Vec<u8>)> = HashSet::new();
        let mut streams = Streams::default();
        for e in leaves {
            let (id, kind) = volume::key_id(&e.key);
            let Some(value) = &e.value else { continue };
            let place = format!("{what}: record of object {id}, type {kind}");
            if kind == 0 || kind > volume::APFS_TYPE_MAX_VALID || e.key.len() < 8 {
                self.refuse(&rules::FS_RECORD, place);
                continue;
            }
            let bad = |want_key: Option<usize>, min_val: usize| -> bool {
                want_key.is_some_and(|k| e.key.len() != k) || value.len() < min_val
            };
            match kind {
                volume::APFS_TYPE_INODE => {
                    if bad(Some(8), volume::INODE_VAL_LEN) {
                        self.refuse(&rules::FS_RECORD, place);
                        continue;
                    }
                    match Inode::read(id, value) {
                        Ok(inode) => {
                            if let Ok(x) = volume::xfields(&value[volume::INODE_VAL_LEN..]) {
                                self.xfields(&place, &x);
                            }
                            inodes.insert(id, inode);
                        }
                        Err(err) => self.refuse(&rules::XFIELDS, format!("{place}: {err}")),
                    }
                }
                volume::APFS_TYPE_DIR_REC => {
                    let name = match volume::drec_name(&e.key, hashed) {
                        Ok(n) => n,
                        Err(err) => {
                            self.refuse(&rules::DIR_ENTRY_FORM, format!("{place}: {err}"));
                            continue;
                        }
                    };
                    if value.len() < volume::DREC_VAL_LEN {
                        self.refuse(&rules::FS_RECORD, place);
                        continue;
                    }
                    let text = name.name.strip_suffix(&[0]);
                    let name_ok = text.is_some_and(|t| {
                        !t.is_empty() && !t.contains(&0) && std::str::from_utf8(t).is_ok()
                    });
                    if !name_ok {
                        self.refuse(
                            &rules::DIR_ENTRY,
                            format!("{place}: a name that is not null-terminated UTF-8"),
                        );
                    }
                    if name.name.len() > volume::NAME_MAX + 1 {
                        self.refuse(
                            &rules::NAME_LENGTH,
                            format!("{place}: {} bytes", name.name.len() - 1),
                        );
                    }
                    let unsettled = case_insensitive
                        && std::str::from_utf8(&name.name)
                            .is_ok_and(|t| t.chars().any(super::unicode::fold_unsettled));
                    if let Some(stored) = name.hash
                        && let Some(want) = volume::name_hash(&name.name, case_insensitive)
                        && stored != want
                    {
                        if unsettled {
                            self.note(format!(
                                "{place}: a name whose folding is not settled (U3) holds the hash {stored:#x}, not judged"
                            ));
                        } else {
                            self.refuse(
                                &rules::NAME_HASH,
                                format!("{place}: {stored:#x}, the name hashes to {want:#x}"),
                            );
                        }
                    }
                    let flags = u16_at(value, 16);
                    if flags & 0x10 != 0 {
                        self.refuse(&rules::DIR_ENTRY, format!("{place}: RESERVED_10 is set"));
                    }
                    let mut sibling = None;
                    match volume::xfields(&value[volume::DREC_VAL_LEN..]) {
                        Ok(x) => {
                            self.xfields(&place, &x);
                            for (t, _, data) in &x.fields {
                                if *t == volume::DREC_EXT_TYPE_SIBLING_ID {
                                    if data.len() == 8 {
                                        sibling = Some(u64_at(data, 0));
                                    } else {
                                        self.refuse(
                                            &rules::SIBLING_LINK,
                                            format!(
                                                "{place}: a sibling field of {} bytes",
                                                data.len()
                                            ),
                                        );
                                    }
                                }
                            }
                        }
                        Err(err) => self.refuse(&rules::XFIELDS, format!("{place}: {err}")),
                    }
                    drecs.push((id, name.name, u64_at(value, 0), flags, sibling));
                }
                volume::APFS_TYPE_XATTR => {
                    let Ok(name) = volume::xattr_name(&e.key) else {
                        self.refuse(&rules::FS_RECORD, place);
                        continue;
                    };
                    let name_ok = name
                        .strip_suffix(&[0])
                        .is_some_and(|t| !t.is_empty() && !t.contains(&0))
                        && name.len() <= volume::XATTR_NAME_MAX;
                    if value.len() < 4 || !name_ok {
                        self.refuse(&rules::XATTR, place);
                        continue;
                    }
                    match volume::xattr_data(value) {
                        Ok(volume::XattrData::Embedded(d))
                            if d.len() > volume::XATTR_MAX_EMBEDDED_SIZE =>
                        {
                            self.refuse(
                                &rules::XATTR,
                                format!("{place}: an embedded value of {} bytes", d.len()),
                            );
                        }
                        Ok(volume::XattrData::Embedded(d)) if name == DECMPFS => {
                            streams.decmpfs.insert(id, d.to_vec());
                        }
                        Ok(volume::XattrData::Stream {
                            id: s,
                            size,
                            alloced,
                            default_crypto_id,
                        }) => {
                            // The field is of the `j_dstream_t` that an
                            // inode's stream has too (pages 106 and 107).
                            if default_crypto_id != 0
                                && sb.fs_flags & volume::APFS_FS_UNENCRYPTED != 0
                            {
                                self.refuse(
                                    &rules::DSTREAM,
                                    format!(
                                        "{place}: default_crypto_id {default_crypto_id} on an unencrypted volume"
                                    ),
                                );
                            }
                            streams.xattr.push((id, s, size, alloced));
                            if name == RESOURCE_FORK {
                                streams.forks.insert(s, (id, size));
                            }
                        }
                        Ok(_) => {}
                        Err(err) => self.refuse(&rules::XATTR, format!("{place}: {err}")),
                    }
                    xattr_names.insert((id, name.to_vec()));
                }
                volume::APFS_TYPE_FILE_EXTENT => {
                    if bad(Some(16), volume::FILE_EXTENT_VAL_LEN)
                        || value.len() != volume::FILE_EXTENT_VAL_LEN
                    {
                        self.refuse(&rules::FS_RECORD, place);
                        continue;
                    }
                    let len = u64_at(value, 0) & volume::J_FILE_EXTENT_LEN_MASK;
                    let phys = u64_at(value, 8);
                    if !len.is_multiple_of(bs)
                        || phys
                            .checked_add(len / bs)
                            .is_none_or(|end| end > c.sb.block_count)
                    {
                        self.refuse(
                            &rules::FILE_EXTENT,
                            format!("{place}: {len} bytes at block {phys}"),
                        );
                        streams.broken = true;
                    } else {
                        if phys != 0 {
                            self.used.add(phys, len / bs);
                        }
                        streams
                            .extents
                            .entry(id)
                            .or_default()
                            .push((u64_at(&e.key, 8), len, phys));
                    }
                    if c.sb.flags & NX_CRYPTO_SW != 0
                        && sb.fs_flags & volume::APFS_FS_UNENCRYPTED == 0
                        && u64_at(value, 16) != volume::CRYPTO_SW_ID
                    {
                        self.refuse(
                            &rules::NX_CRYPTO_SW,
                            format!("{place}: crypto_id {}", u64_at(value, 16)),
                        );
                    }
                }
                volume::APFS_TYPE_DSTREAM_ID => {
                    if bad(Some(8), volume::DSTREAM_ID_VAL_LEN)
                        || value.len() != volume::DSTREAM_ID_VAL_LEN
                    {
                        self.refuse(&rules::FS_RECORD, place);
                        continue;
                    }
                    streams.ids.insert(id, u32_at(value, 0));
                }
                volume::APFS_TYPE_SIBLING_LINK => {
                    if bad(Some(16), volume::SIBLING_VAL_LEN)
                        || usize::from(u16_at(value, 8)) != value.len() - volume::SIBLING_VAL_LEN
                    {
                        self.refuse(&rules::FS_RECORD, place);
                        continue;
                    }
                    sibling_links.insert(
                        (id, u64_at(&e.key, 8)),
                        (u64_at(value, 0), value[volume::SIBLING_VAL_LEN..].to_vec()),
                    );
                }
                volume::APFS_TYPE_SIBLING_MAP => {
                    if bad(Some(8), 8) || value.len() != 8 {
                        self.refuse(&rules::FS_RECORD, place);
                        continue;
                    }
                    sibling_maps.insert(id, u64_at(value, 0));
                }
                volume::APFS_TYPE_DIR_STATS => {
                    if bad(Some(8), volume::DIR_STATS_VAL_LEN)
                        || value.len() != volume::DIR_STATS_VAL_LEN
                    {
                        self.refuse(&rules::FS_RECORD, place);
                        continue;
                    }
                    dir_stats.insert(id, (u64_at(value, 0), u64_at(value, 8)));
                }
                volume::APFS_TYPE_FILE_INFO => {
                    if bad(Some(16), 3) {
                        self.refuse(&rules::FS_RECORD, place);
                        continue;
                    }
                    let info_type = (u64_at(&e.key, 8) >> 56) as u8;
                    let size = usize::from(value[2]);
                    let ok = info_type == 1
                        && value.len() >= 3 + size
                        && hash.is_none_or(|t| t.size() == size);
                    if !ok {
                        self.refuse(
                            &rules::FILE_INFO,
                            format!("{place}: type {info_type}, hash size {size}"),
                        );
                    } else {
                        streams.hashes.entry(id).or_default().push((
                            u64_at(&e.key, 8) & volume::J_FILE_EXTENT_LEN_MASK,
                            u64::from(u16_at(value, 0)),
                            value[3..3 + size].to_vec(),
                        ));
                    }
                }
                _ => {}
            }
        }
        // The rules across records. The root and the private directory
        // have their plain numbers on Apple's system volumes of a group,
        // where page 96 adds UNIFIED_ID_SPACE_MARK (O22): either is taken.
        let reserved = |n: u64| -> u64 {
            if mark != 0 && !inodes.contains_key(&n) && inodes.contains_key(&(n + mark)) {
                n + mark
            } else {
                n
            }
        };
        let root = reserved(volume::ROOT_DIR_INO_NUM);
        match inodes.get(&root) {
            Some(i)
                if i.is_dir()
                    && (i.parent_id == volume::ROOT_DIR_PARENT
                        || i.parent_id == volume::ROOT_DIR_PARENT + mark) => {}
            _ => self.refuse(&rules::ROOT_DIRECTORY, format!("{what}: inode {root}")),
        }
        let private = reserved(volume::PRIV_DIR_INO_NUM);
        if !inodes.get(&private).is_some_and(Inode::is_dir) {
            self.refuse(
                &rules::PRIVATE_DIRECTORY,
                format!("{what}: inode {private}"),
            );
        }
        let sentinel = |n: u64| n == volume::ROOT_DIR_PARENT || n == volume::ROOT_DIR_PARENT + mark;
        let mut children: HashMap<u64, i64> = HashMap::new();
        let mut links: HashMap<u64, i64> = HashMap::new();
        let mut kept: HashMap<u64, i64> = HashMap::new();
        for (parent, name, file_id, flags, _) in &drecs {
            let place = format!(
                "{what}: the entry {} in {parent}",
                String::from_utf8_lossy(name)
            );
            if *parent == volume::PURGEABLE_DIR_INO_NUM + mark {
                continue;
            }
            // Apple names the root and the private directory in
            // ROOT_DIR_PARENT, which no inode is (page 96, O22).
            if sentinel(*parent) {
                if *file_id != root && *file_id != private {
                    self.refuse(
                        &rules::DIR_ENTRY,
                        format!("{place}: ROOT_DIR_PARENT holds inode {file_id}"),
                    );
                }
                continue;
            }
            *children.entry(*parent).or_default() += 1;
            *links.entry(*file_id).or_default() += 1;
            if *parent == private {
                *kept.entry(*file_id).or_default() += 1;
            }
            if !inodes.get(parent).is_some_and(Inode::is_dir) {
                self.refuse(
                    &rules::DIR_ENTRY,
                    format!("{place}: its parent is not a directory"),
                );
            }
            match inodes.get(file_id) {
                None => self.refuse(&rules::DIR_ENTRY, format!("{place}: no inode {file_id}")),
                Some(i) if (i.mode >> 12) != flags & 0xf => self.refuse(
                    &rules::DIR_ENTRY,
                    format!(
                        "{place}: type {}, the inode's mode {:#o}",
                        flags & 0xf,
                        i.mode
                    ),
                ),
                Some(_) => {}
            }
        }
        const MODES: [u16; 8] = [
            0o010000, 0o020000, 0o040000, 0o060000, 0o100000, 0o120000, 0o140000, 0o160000,
        ];
        const VALID_INODE_FLAGS: u64 = 0x7f_ffdf;
        for (id, i) in &inodes {
            let place = format!("{what}: inode {id}");
            let both_forks = i.internal_flags & 0xc000 == 0xc000;
            if !MODES.contains(&(i.mode & volume::S_IFMT))
                || i.internal_flags & !VALID_INODE_FLAGS != 0
                || both_forks
                || (i.internal_flags & 0x2 != 0 && !i.is_dir())
            {
                self.refuse(
                    &rules::INODE,
                    format!("{place}: mode {:#o}, flags {:#x}", i.mode, i.internal_flags),
                );
            }
            if let Some(crypto) = i.default_crypto_id
                && crypto != 0
                && sb.fs_flags & volume::APFS_FS_UNENCRYPTED != 0
            {
                self.refuse(
                    &rules::DSTREAM,
                    format!("{place}: default_crypto_id {crypto} on an unencrypted volume"),
                );
            }
            if let Some((size, alloced)) = i.dstream
                && (alloced < size || i.mode & volume::S_IFMT != volume::S_IFREG)
            {
                self.refuse(
                    &rules::DSTREAM,
                    format!(
                        "{place}: mode {:#o}, size {size}, alloced {alloced}",
                        i.mode
                    ),
                );
            }
            if !group && *id >= volume::MIN_USER_INO_NUM && *id >= sb.next_obj_id {
                self.refuse(
                    &rules::NEXT_OBJECT_ID,
                    format!("{place}: apfs_next_obj_id {}", sb.next_obj_id),
                );
            }
            let top = *id == root || (*id == private && sentinel(i.parent_id));
            if !top && !inodes.get(&i.parent_id).is_some_and(Inode::is_dir) {
                self.refuse(&rules::PARENT, format!("{place}: parent {}", i.parent_id));
            }
            let count = if i.is_dir() {
                children.get(id)
            } else {
                links.get(id)
            }
            .copied()
            .unwrap_or(0);
            // An entry of the private directory is a record of the
            // implementation, so it need not be a hard link (pages 76, 96).
            let kept = kept.get(id).copied().unwrap_or(0);
            let recorded = i64::from(i.nchildren_or_nlink);
            if recorded != count && (i.is_dir() || recorded != count - kept) {
                let rule = if i.is_dir() {
                    rules::DIR_CHILDREN
                } else {
                    rules::LINK_COUNT
                };
                self.refuse(
                    &rule,
                    format!("{place}: {} recorded, {count} found", i.nchildren_or_nlink),
                );
            }
            if i.mode & volume::S_IFMT == volume::S_IFLNK {
                let mut name = volume::SYMLINK_EA_NAME.to_vec();
                name.push(0);
                if !xattr_names.contains(&(*id, name)) {
                    self.refuse(&rules::SYMLINK, place);
                }
            }
        }
        self.links(
            what,
            sb,
            &inodes,
            &drecs,
            &sibling_links,
            &sibling_maps,
            Sentinel { private, mark },
        );
        self.entry_names(what, hashed, case_insensitive, &drecs);
        self.dir_stats(what, &inodes, &drecs, &dir_stats);
        if sb.sealed() {
            streams.extents.clear();
        } else {
            self.streams(what, &inodes, &mut streams);
        }
        streams
    }

    /// The data streams of an unsealed volume: their dstream-id records,
    /// their users and their file extents (pages 104 to 107; apfsck
    /// `check_dstream_stats`, `parse_extent_record`, MQ13). A sealed volume
    /// keeps its extents in the file extent tree and is not judged here
    /// (O49).
    fn streams(&mut self, what: &str, inodes: &BTreeMap<u64, Inode>, streams: &mut Streams) {
        // stream -> (inode users, attribute users, size, alloced)
        let mut users: BTreeMap<u64, (u32, u32, u64, u64)> = BTreeMap::new();
        for i in inodes.values() {
            if let Some((size, alloced)) = i.dstream {
                let u = users.entry(i.private_id).or_insert((0, 0, size, alloced));
                u.0 += 1;
            }
        }
        for &(_, id, size, alloced) in &streams.xattr {
            let u = users.entry(id).or_insert((0, 0, size, alloced));
            u.1 += 1;
        }
        for (id, (files, attrs, size, alloced)) in &users {
            let place = format!("{what}: data stream {id}");
            let recorded = streams.ids.get(id);
            let ok = *id >= volume::MIN_USER_INO_NUM
                && match (*files, *attrs) {
                    (0, 1) => recorded.is_none(),
                    (n, 0) => recorded == Some(&n),
                    _ => false,
                };
            if !ok {
                self.refuse(
                    &rules::DSTREAM_ID,
                    format!(
                        "{place}: {files} inodes and {attrs} attributes use it, its dstream-id record holds {recorded:?}"
                    ),
                );
            }
            if alloced < size || streams.broken {
                continue;
            }
            let mut ext = streams.extents.get(id).cloned().unwrap_or_default();
            ext.sort();
            let mut at = 0u64;
            let mut fault = None;
            for &(logical, len, phys) in &ext {
                if len == 0 || logical != at {
                    fault = Some(format!(
                        "an extent of {len} bytes at {logical}, expected at {at}"
                    ));
                    break;
                }
                if phys == 0 && *attrs > 0 {
                    fault = Some(format!("a hole at {logical} in an attribute's stream"));
                    break;
                }
                at = at.saturating_add(len);
            }
            if fault.is_none() && at != *alloced {
                fault = Some(format!("extents of {at} bytes, alloced_size {alloced}"));
            }
            if let Some(f) = fault {
                self.refuse(&rules::FILE_EXTENTS, format!("{place}: {f}"));
            }
        }
        for id in streams.ids.keys() {
            if !users.contains_key(id) {
                self.refuse(
                    &rules::DSTREAM_ID,
                    format!("{what}: a dstream-id record of {id}, a stream nothing uses"),
                );
            }
        }
        for (id, ext) in &streams.extents {
            if !users.contains_key(id) {
                self.refuse(
                    &rules::FILE_EXTENTS,
                    format!(
                        "{what}: {} file extents of {id}, a stream nothing uses",
                        ext.len()
                    ),
                );
            }
        }
    }

    /// The extent-reference trees of a volume, its own and those its
    /// snapshots took (N3, O51), against its file extents (page 103; apfsck
    /// `parse_phys_ext_record`, `free_dstream`, `v_extent_table`, MQ13).
    fn extent_refs(&mut self, v: &Volume, what: &str, streams: Option<&Streams>) {
        let c = self.c;
        let sb = &v.sb;
        let mut found = Vec::new();
        if sb.extentref_tree_oid != 0 {
            let storage = Storage::of(sb.extentref_tree_type).unwrap_or(Storage::Physical);
            let omap = (storage == Storage::Virtual).then_some(&v.omap);
            match c.tree_root(sb.extentref_tree_oid, storage, omap) {
                Ok((addr, bytes)) => {
                    let load = c.loader(storage, omap, Container::node_size(&bytes));
                    let spec = TreeSpec {
                        what: format!("{what}'s extent-reference tree"),
                        subtype: Some(object::OBJECT_TYPE_BLOCKREFTREE),
                        key_size: None,
                        val_size: None,
                        order: None,
                        strict: false,
                        hash: None,
                        load: &*load,
                    };
                    match self.tree(&spec, addr, bytes) {
                        Some(leaves) => found = leaves,
                        None => return,
                    }
                }
                Err(e) => {
                    self.error(&e);
                    return;
                }
            }
        }
        let mut new: Vec<volume::PhysExtent> = Vec::new();
        let mut update = false;
        for e in &found {
            let Some(value) = &e.value else { continue };
            let place = format!("{what}: physical extent {}", volume::key_id(&e.key).0);
            let Some(p) = volume::PhysExtent::read(&e.key, value) else {
                self.refuse(
                    &rules::PHYS_EXTENT,
                    format!(
                        "{place}: a record of {} and {} bytes",
                        e.key.len(),
                        value.len()
                    ),
                );
                continue;
            };
            let owner_ok = match p.kind {
                volume::APFS_KIND_NEW => {
                    p.owner >= volume::MIN_USER_INO_NUM && p.owner < sb.next_obj_id
                }
                volume::APFS_KIND_UPDATE => p.owner == volume::OWNING_OBJ_ID_INVALID,
                _ => false,
            };
            let inside = p
                .addr
                .checked_add(p.blocks)
                .is_some_and(|end| end <= c.sb.block_count);
            if !owner_ok || p.blocks == 0 || !inside || p.refcnt == 0 {
                self.refuse(
                    &rules::PHYS_EXTENT,
                    format!(
                        "{place}: kind {}, owner {}, {} blocks, refcnt {}",
                        p.kind, p.owner, p.blocks, p.refcnt
                    ),
                );
                continue;
            }
            self.used.add(p.addr, p.blocks);
            if p.kind == volume::APFS_KIND_NEW {
                new.push(p);
            } else {
                update = true;
            }
        }
        // The snapshots' trees, whose form [`Checker::snapshots`] judges.
        for p in v.snapshot_extents(c) {
            let end = p.addr.checked_add(p.blocks);
            if p.blocks == 0 || end.is_none_or(|end| end > c.sb.block_count) {
                self.refuse(
                    &rules::PHYS_EXTENT,
                    format!(
                        "{what}: a snapshot's physical extent at {}, {} blocks",
                        p.addr, p.blocks
                    ),
                );
                continue;
            }
            self.used.add(p.addr, p.blocks);
            if p.kind == volume::APFS_KIND_NEW {
                new.push(p);
            } else {
                update = true;
            }
        }
        new.sort_by_key(|p| p.addr);
        for w in new.windows(2) {
            if w[0].addr + w[0].blocks > w[1].addr {
                self.refuse(
                    &rules::PHYS_EXTENT,
                    format!(
                        "{what}: the physical extents at {} and {} overlap",
                        w[0].addr, w[1].addr
                    ),
                );
            }
        }
        let Some(streams) = streams.filter(|s| !s.broken && !sb.sealed()) else {
            return;
        };
        if update {
            self.note(format!(
                "{what}: an extent-reference tree with APFS_KIND_UPDATE records, whose reference counts are not judged"
            ));
            return;
        }
        // physical extent -> the streams whose extents lie in it
        let mut refs: Vec<HashSet<u64>> = vec![HashSet::new(); new.len()];
        for (id, ext) in &streams.extents {
            for &(_, len, phys) in ext {
                if phys == 0 {
                    continue;
                }
                let (mut b, end) = (phys, phys + len / u64::from(c.block_size));
                while b < end {
                    let at = new.partition_point(|p| p.addr + p.blocks <= b);
                    match new.get(at).filter(|p| p.addr <= b && b < p.addr + p.blocks) {
                        Some(p) => {
                            refs[at].insert(*id);
                            b = p.addr + p.blocks;
                        }
                        None => {
                            self.refuse(
                                &rules::EXTENT_REFS,
                                format!(
                                    "{what}: block {b} of data stream {id} lies in no physical extent"
                                ),
                            );
                            break;
                        }
                    }
                }
            }
        }
        for (p, r) in new.iter().zip(&refs) {
            // A file and its clone may each keep other blocks of one extent:
            // two streams, and one reference to each block.
            if p.refcnt as usize != r.len() && !each_block_used(streams, r, p, c.block_size) {
                self.refuse(
                    &rules::EXTENT_REFS,
                    format!(
                        "{what}: the physical extent at {} of {} blocks has refcnt {}, {} streams use it",
                        p.addr,
                        p.blocks,
                        p.refcnt,
                        r.len()
                    ),
                );
            }
        }
    }

    /// Hard links, sibling links and maps, and the primary link of each
    /// inode (pages 76, 115 and 116, O37).
    #[allow(clippy::too_many_arguments)]
    fn links(
        &mut self,
        what: &str,
        sb: &volume::Superblock,
        inodes: &BTreeMap<u64, Inode>,
        drecs: &[Drec],
        sibling_links: &BTreeMap<(u64, u64), (u64, Vec<u8>)>,
        sibling_maps: &BTreeMap<u64, u64>,
        s: Sentinel,
    ) {
        let sentinel =
            |n: u64| n == volume::ROOT_DIR_PARENT || n == volume::ROOT_DIR_PARENT + s.mark;
        let mut by_file: BTreeMap<u64, Vec<&Drec>> = BTreeMap::new();
        for d in drecs {
            if d.0 != volume::PURGEABLE_DIR_INO_NUM + s.mark {
                by_file.entry(d.2).or_default().push(d);
            }
        }
        for (id, i) in inodes {
            let place = format!("{what}: inode {id}");
            let entries = by_file.get(id).map(Vec::as_slice).unwrap_or(&[]);
            if i.is_dir() && entries.len() > 1 {
                self.refuse(
                    &rules::DIR_LINKS,
                    format!("{place}: a directory named by {} entries", entries.len()),
                );
            }
            // A file in the private directory is not judged: it keeps the
            // name and parent it had (apfsck `free_inode_names`).
            if entries.iter().any(|d| d.0 == s.private) {
                continue;
            }
            let multi = !i.is_dir() && entries.len() > 1;
            for d in entries {
                let entry = format!("{place}: the entry {} in {}", show(&d.1), d.0);
                match d.4 {
                    None if multi => self.refuse(
                        &rules::SIBLING_LINK,
                        format!(
                            "{entry} of a file of {} links carries no sibling identifier",
                            entries.len()
                        ),
                    ),
                    None => {}
                    Some(sib) => match sibling_links.get(&(*id, sib)) {
                        Some((parent, name)) if *parent == d.0 && *name == d.1 => {}
                        Some((parent, name)) => self.refuse(
                            &rules::SIBLING_LINK,
                            format!(
                                "{entry}: its sibling {sib} names {} in {parent}",
                                show(name)
                            ),
                        ),
                        None => self.refuse(
                            &rules::SIBLING_LINK,
                            format!("{entry}: no sibling-link record {sib}"),
                        ),
                    },
                }
            }
            for (sib, _) in sibling_links
                .range((*id, 0)..=(*id, u64::MAX))
                .map(|((_, sib), v)| (sib, v))
            {
                if !entries.iter().any(|d| d.4 == Some(*sib)) {
                    self.refuse(
                        &rules::SIBLING_LINK,
                        format!("{place}: a sibling-link record {sib} that no entry carries"),
                    );
                }
            }
            let primary = if multi {
                entries.iter().filter(|d| d.4.is_some()).min_by_key(|d| d.4)
            } else {
                entries.first()
            };
            let Some(p) = primary else { continue };
            // A parent that names no directory is the rule `parent`'s.
            let parent_ok = (sentinel(i.parent_id) && sentinel(p.0))
                || inodes.get(&i.parent_id).is_some_and(Inode::is_dir);
            let same = i.parent_id == p.0 || (sentinel(i.parent_id) && sentinel(p.0));
            if parent_ok && !same {
                self.refuse(
                    &rules::PRIMARY_LINK,
                    format!(
                        "{place}: parent {}, its primary link is in {}",
                        i.parent_id, p.0
                    ),
                );
            }
            match &i.name {
                Some(n) if *n != p.1 => self.refuse(
                    &rules::PRIMARY_LINK,
                    format!(
                        "{place}: named {}, its primary link {}",
                        show(n),
                        show(&p.1)
                    ),
                ),
                None if multi => self.refuse(
                    &rules::PRIMARY_LINK,
                    format!(
                        "{place}: a file of {} links without INO_EXT_TYPE_NAME",
                        entries.len()
                    ),
                ),
                _ => {}
            }
        }
        let group = sb.features & volume::APFS_FEATURE_VOLGRP_SYSTEM_INO_SPACE != 0;
        for (file, sib) in sibling_links.keys() {
            let place = format!("{what}: the sibling {sib} of inode {file}");
            if *sib < volume::MIN_USER_INO_NUM || (!group && *sib >= sb.next_obj_id) {
                self.refuse(
                    &rules::SIBLING_MAP,
                    format!("{place}: apfs_next_obj_id {}", sb.next_obj_id),
                );
            }
            if sibling_maps.get(sib) != Some(file) {
                self.refuse(
                    &rules::SIBLING_MAP,
                    format!("{place}: its map names {:?}", sibling_maps.get(sib)),
                );
            }
        }
        for (sib, file) in sibling_maps {
            if !sibling_links.contains_key(&(*file, *sib)) {
                self.refuse(
                    &rules::SIBLING_MAP,
                    format!(
                        "{what}: the sibling map {sib} names inode {file}, which has no such link"
                    ),
                );
            }
        }
    }

    /// No two entries of a directory with one name as a volume with hashed
    /// keys compares them (page 69).
    fn entry_names(&mut self, what: &str, hashed: bool, case_insensitive: bool, drecs: &[Drec]) {
        if !hashed {
            return;
        }
        let mut seen: HashMap<(u64, Vec<u32>), Vec<u8>> = HashMap::new();
        for d in drecs {
            let Some(text) =
                d.1.strip_suffix(&[0])
                    .and_then(|t| std::str::from_utf8(t).ok())
            else {
                continue;
            };
            let key = (d.0, super::unicode::normalize(text, case_insensitive));
            if let Some(other) = seen.insert(key, d.1.clone()) {
                self.refuse(
                    &rules::NAME_UNIQUE,
                    format!(
                        "{what}: the entries {} and {} of directory {} are one name",
                        show(&other),
                        show(&d.1),
                        d.0
                    ),
                );
            }
        }
    }

    /// Directory stats (page 81, O38).
    fn dir_stats(
        &mut self,
        what: &str,
        inodes: &BTreeMap<u64, Inode>,
        drecs: &[Drec],
        stats: &BTreeMap<u64, (u64, u64)>,
    ) {
        let kept = |i: &Inode| {
            (i.internal_flags & volume::INODE_MAINTAIN_DIR_STATS != 0)
                .then_some(i.dir_stats)
                .flatten()
        };
        let mut sums: BTreeMap<u64, (u64, u64)> = BTreeMap::new();
        let mut origins: BTreeMap<u64, u32> = BTreeMap::new();
        for (id, i) in inodes {
            let place = format!("{what}: inode {id}");
            let flag = i.internal_flags & volume::INODE_MAINTAIN_DIR_STATS != 0;
            if flag != i.dir_stats.is_some() {
                self.refuse(
                    &rules::DIR_STATS,
                    format!(
                        "{place}: INODE_MAINTAIN_DIR_STATS {}, INO_EXT_TYPE_DIR_STATS_KEY {:?}",
                        if flag { "set" } else { "clear" },
                        i.dir_stats
                    ),
                );
                continue;
            }
            let parent = inodes.get(&i.parent_id).and_then(kept);
            match i.dir_stats {
                Some(s) => {
                    if !stats.contains_key(&s) {
                        self.refuse(&rules::DIR_STATS, format!("{place}: no stats record {s}"));
                    }
                    if i.internal_flags & volume::INODE_DIR_STATS_ORIGIN != 0 {
                        *origins.entry(s).or_default() += 1;
                    } else if parent != Some(s) {
                        self.refuse(
                            &rules::DIR_STATS,
                            format!("{place}: keeps the stats {s}, its parent {parent:?}"),
                        );
                    }
                    sums.entry(s).or_default().0 +=
                        u64::try_from(i.nchildren_or_nlink).unwrap_or(0);
                }
                None if i.is_dir() && parent.is_some() => self.refuse(
                    &rules::DIR_STATS,
                    format!("{place}: a directory below the stats {parent:?} that keeps none"),
                ),
                None => {}
            }
        }
        for d in drecs {
            if let Some(s) = inodes.get(&d.0).and_then(kept)
                && let Some(f) = inodes.get(&d.2)
                && !f.is_dir()
            {
                sums.entry(s).or_default().1 += f.dstream.map_or(0, |x| x.0);
            }
        }
        for (s, (children, size)) in stats {
            let place = format!("{what}: the stats {s}");
            let n = origins.get(s).copied().unwrap_or(0);
            if n != 1 {
                self.refuse(&rules::DIR_STATS, format!("{place}: {n} origins"));
            }
            let (c, t) = sums.get(s).copied().unwrap_or_default();
            if (*children, *size) != (c, t) {
                self.refuse(
                    &rules::DIR_STATS,
                    format!(
                        "{place}: {children} children and {size} bytes recorded, {c} and {t} found"
                    ),
                );
            }
        }
    }

    fn xfields(&mut self, place: &str, x: &volume::Xfields) {
        let mut types = HashSet::new();
        let unique = x.fields.iter().all(|(t, _, _)| types.insert(*t));
        if !unique || x.end != x.used {
            self.refuse(
                &rules::XFIELDS,
                format!(
                    "{place}: {} fields, used {}, they end at {}",
                    x.fields.len(),
                    x.used,
                    x.end
                ),
            );
        }
    }
}
