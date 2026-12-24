//! A volume: its superblock (the reference, pages 51 to 70), the records of
//! its file-system tree (pages 71 to 114), a path lookup and a file read,
//! and the integrity metadata of a sealed volume (pages 150 to 158).

use std::cmp::Ordering;

use super::btree;
use super::check::{fail, rules};
use super::container::{Container, Omap};
use super::object::{self, Header, OBJECT_TYPE_FS, OBJECT_TYPE_INTEGRITY_META, Storage};
use super::{u16_at, u32_at, u64_at};

/// `APFS_MAGIC`, the characters `APSB` (page 60).
pub const APFS_MAGIC: u32 = u32::from_le_bytes(*b"APSB");

pub const APFS_FEATURE_DEFRAG_PRERELEASE: u64 = 0x1;
pub const APFS_FEATURE_VOLGRP_SYSTEM_INO_SPACE: u64 = 0x10;
pub const APFS_INCOMPAT_CASE_INSENSITIVE: u64 = 0x1;
/// `APFS_INCOMPAT_NORMALIZATION_INSENSITIVE` (page 69).
pub const APFS_INCOMPAT_NORMALIZATION_INSENSITIVE: u64 = 0x8;
pub const APFS_INCOMPAT_SEALED_VOLUME: u64 = 0x20;
/// The wider of the two masks the reference gives (O12): page 69.
pub const APFS_INCOMPAT_KNOWN: u64 = 0x7f;
/// The wider of the two masks the reference gives (O12): page 61.
pub const APFS_FS_FLAGS_KNOWN: u64 = 0x1ff;

pub const APFS_VOL_ROLE_NONE: u16 = 0x0000;
pub const APFS_VOL_ROLE_SYSTEM: u16 = 0x0001;
pub const APFS_VOL_ROLE_USER: u16 = 0x0002;
pub const APFS_VOL_ROLE_RECOVERY: u16 = 0x0004;
pub const APFS_VOL_ROLE_VM: u16 = 0x0008;
pub const APFS_VOL_ROLE_PREBOOT: u16 = 0x0010;
pub const APFS_VOL_ROLE_INSTALLER: u16 = 0x0020;
/// `APFS_VOL_ROLE_DATA`, the first role of the enumerated form (page 63).
pub const APFS_VOL_ROLE_DATA: u16 = 1 << APFS_VOLUME_ENUM_SHIFT;
/// `APFS_VOL_ROLE_XART` and `APFS_VOL_ROLE_HARDWARE` of the enumerated
/// form (page 63): the two volumes of the iSC container that hold the
/// secure storage of the machine and its hardware settings.
pub const APFS_VOL_ROLE_XART: u16 = 4 << APFS_VOLUME_ENUM_SHIFT;
pub const APFS_VOL_ROLE_HARDWARE: u16 = 5 << APFS_VOLUME_ENUM_SHIFT;
/// `APFS_FS_UNENCRYPTED` (page 61).
pub const APFS_FS_UNENCRYPTED: u64 = 0x1;
pub const APFS_VOLUME_ENUM_SHIFT: u16 = 6;

/// The record types (page 84).
pub const APFS_TYPE_SNAP_METADATA: u8 = 1;
pub const APFS_TYPE_EXTENT: u8 = 2;
pub const APFS_TYPE_INODE: u8 = 3;
pub const APFS_TYPE_XATTR: u8 = 4;
pub const APFS_TYPE_SIBLING_LINK: u8 = 5;
pub const APFS_TYPE_DSTREAM_ID: u8 = 6;
pub const APFS_TYPE_CRYPTO_STATE: u8 = 7;
pub const APFS_TYPE_FILE_EXTENT: u8 = 8;
pub const APFS_TYPE_DIR_REC: u8 = 9;
pub const APFS_TYPE_DIR_STATS: u8 = 10;
pub const APFS_TYPE_SNAP_NAME: u8 = 11;
pub const APFS_TYPE_SIBLING_MAP: u8 = 12;
pub const APFS_TYPE_FILE_INFO: u8 = 13;
pub const APFS_TYPE_MAX_VALID: u8 = 13;

pub const OBJ_ID_MASK: u64 = 0x0fff_ffff_ffff_ffff;
pub const OBJ_TYPE_SHIFT: u32 = 60;

/// The inode numbers of page 96.
pub const ROOT_DIR_PARENT: u64 = 1;
pub const ROOT_DIR_INO_NUM: u64 = 2;
pub const PRIV_DIR_INO_NUM: u64 = 3;
pub const PURGEABLE_DIR_INO_NUM: u64 = 7;
pub const MIN_USER_INO_NUM: u64 = 16;
/// The least `apfs_next_doc_id` of a volume (the reference names the
/// constant MIN_DOC_ID beside the inode numbers; the guest's own check of
/// the file system refuses a volume below it, card MC12e stop S14).
pub const MIN_DOC_ID: u32 = 3;
pub const UNIFIED_ID_SPACE_MARK: u64 = 0x0800_0000_0000_0000;

/// The size of `j_inode_val_t` up to its extended fields (page 74).
pub const INODE_VAL_LEN: usize = 92;
/// The size of `j_drec_val_t` up to its extended fields (page 79).
pub const DREC_VAL_LEN: usize = 18;
pub const J_DREC_LEN_MASK: u32 = 0x3ff;
pub const J_DREC_HASH_SHIFT: u32 = 10;
/// `DREC_TYPE_MASK` (page 79): the file type of a directory entry's flags.
pub const DREC_TYPE_MASK: u16 = 0x000f;
/// The longest name of a directory entry, in bytes without its null
/// character: apfsck refuses a longer one (`read_dir_rec_key`, MQ13).
pub const NAME_MAX: usize = 255;
/// `DREC_EXT_TYPE_SIBLING_ID` (page 110).
pub const DREC_EXT_TYPE_SIBLING_ID: u8 = 1;
/// `INO_EXT_TYPE_NAME` and `INO_EXT_TYPE_DIR_STATS_KEY` (page 110).
pub const INO_EXT_TYPE_NAME: u8 = 4;
pub const INO_EXT_TYPE_DIR_STATS_KEY: u8 = 10;
/// `INODE_MAINTAIN_DIR_STATS` and `INODE_DIR_STATS_ORIGIN` (page 87).
pub const INODE_MAINTAIN_DIR_STATS: u64 = 0x2;
pub const INODE_DIR_STATS_ORIGIN: u64 = 0x4;
/// The size of `j_dir_stats_val_t` (page 81).
pub const DIR_STATS_VAL_LEN: usize = 32;
/// The size of `j_sibling_val_t` up to its name (page 115).
pub const SIBLING_VAL_LEN: usize = 10;

pub const INO_EXT_TYPE_DSTREAM: u8 = 8;
/// The size of `j_dstream_t` (page 106).
pub const DSTREAM_LEN: usize = 40;

pub const XATTR_DATA_STREAM: u16 = 0x1;
pub const XATTR_DATA_EMBEDDED: u16 = 0x2;
pub const XATTR_MAX_EMBEDDED_SIZE: usize = 3804;
pub const SYMLINK_EA_NAME: &[u8] = b"com.apple.fs.symlink";

pub const J_FILE_EXTENT_LEN_MASK: u64 = 0x00ff_ffff_ffff_ffff;
/// The size of `j_file_extent_val_t` (page 104).
pub const FILE_EXTENT_VAL_LEN: usize = 24;
/// The size of `j_dstream_id_val_t` (page 105).
pub const DSTREAM_ID_VAL_LEN: usize = 4;
/// The size of `j_xattr_dstream_t` (page 107).
pub const XATTR_DSTREAM_LEN: usize = 48;
/// `j_phys_ext_val_t` (page 103): its size, the masks of `len_and_kind`,
/// the kinds (page 99) and `OWNING_OBJ_ID_INVALID`.
pub const PHYS_EXT_VAL_LEN: usize = 20;
pub const PEXT_LEN_MASK: u64 = 0x0fff_ffff_ffff_ffff;
pub const PEXT_KIND_SHIFT: u32 = 60;
pub const APFS_KIND_NEW: u8 = 1;
pub const APFS_KIND_UPDATE: u8 = 2;
pub const OWNING_OBJ_ID_INVALID: u64 = !0;
/// The longest extended attribute name, its null character included:
/// apfsck refuses a longer one (`read_xattr_key`, MQ13).
pub const XATTR_NAME_MAX: usize = 256;
/// `CRYPTO_SW_ID` (page 144).
pub const CRYPTO_SW_ID: u64 = 4;

pub const S_IFMT: u16 = 0o170000;
pub const S_IFDIR: u16 = 0o040000;
pub const S_IFREG: u16 = 0o100000;
pub const S_IFLNK: u16 = 0o120000;

/// The largest file the reader reads whole: a limit of the reader.
pub const MAX_FILE: u64 = 1 << 26;

/// `apfs_superblock_t` (pages 51 and 52), the fields the reader uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Superblock {
    pub header: Header,
    pub magic: u32,
    pub fs_index: u32,
    pub features: u64,
    pub readonly_compatible_features: u64,
    pub incompatible_features: u64,
    pub root_tree_type: u32,
    pub extentref_tree_type: u32,
    pub snap_meta_tree_type: u32,
    pub omap_oid: u64,
    pub root_tree_oid: u64,
    pub extentref_tree_oid: u64,
    pub snap_meta_tree_oid: u64,
    pub next_obj_id: u64,
    pub fs_flags: u64,
    pub volname: String,
    pub next_doc_id: u32,
    pub role: u16,
    pub volume_group_id: [u8; 16],
    pub integrity_meta_oid: u64,
    pub fext_tree_oid: u64,
    pub fext_tree_type: u32,
}

/// The size of `apfs_superblock_t` up to its last field.
pub const SUPERBLOCK_LEN: usize = 1056;

impl Superblock {
    pub fn read(block: &[u8]) -> Result<Superblock, String> {
        if block.len() < SUPERBLOCK_LEN {
            return Err("a block too short for a volume superblock".into());
        }
        let name = &block[704..960];
        let end = name.iter().position(|b| *b == 0).unwrap_or(name.len());
        let mut volume_group_id = [0; 16];
        volume_group_id.copy_from_slice(&block[1008..1024]);
        Ok(Superblock {
            header: Header::read(block)?,
            magic: u32_at(block, 32),
            fs_index: u32_at(block, 36),
            features: u64_at(block, 40),
            readonly_compatible_features: u64_at(block, 48),
            incompatible_features: u64_at(block, 56),
            root_tree_type: u32_at(block, 116),
            extentref_tree_type: u32_at(block, 120),
            snap_meta_tree_type: u32_at(block, 124),
            omap_oid: u64_at(block, 128),
            root_tree_oid: u64_at(block, 136),
            extentref_tree_oid: u64_at(block, 144),
            snap_meta_tree_oid: u64_at(block, 152),
            next_obj_id: u64_at(block, 176),
            fs_flags: u64_at(block, 264),
            volname: String::from_utf8_lossy(&name[..end]).into_owned(),
            next_doc_id: u32_at(block, 960),
            role: u16_at(block, 964),
            volume_group_id,
            integrity_meta_oid: u64_at(block, 1024),
            fext_tree_oid: u64_at(block, 1032),
            fext_tree_type: u32_at(block, 1040),
        })
    }

    pub fn sealed(&self) -> bool {
        self.incompatible_features & APFS_INCOMPAT_SEALED_VOLUME != 0
    }

    pub fn case_insensitive(&self) -> bool {
        self.incompatible_features & APFS_INCOMPAT_CASE_INSENSITIVE != 0
    }

    /// Whether the volume's directory entry keys are hashed (O4): on a
    /// volume that is case-insensitive or normalization-insensitive.
    pub fn hashed_names(&self) -> bool {
        self.case_insensitive()
            || self.incompatible_features & APFS_INCOMPAT_NORMALIZATION_INSENSITIVE != 0
    }
}

/// `integrity_meta_phys_t` (page 150), with the root hash it points at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Integrity {
    pub addr: u64,
    pub header: Header,
    pub version: u32,
    pub flags: u32,
    pub hash_type: u32,
    pub root_hash_offset: u32,
    pub broken_xid: u64,
    /// `None` when the hash type is unknown or the offset leaves the
    /// object.
    pub root_hash: Option<Vec<u8>>,
}

pub const APFS_SEAL_BROKEN: u32 = 1;

/// The hash algorithms of page 152 and their sizes (page 153).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HashType {
    Sha256,
    Sha512_256,
    Sha384,
    Sha512,
}

impl HashType {
    pub fn of(value: u32) -> Option<HashType> {
        match value {
            1 => Some(HashType::Sha256),
            2 => Some(HashType::Sha512_256),
            3 => Some(HashType::Sha384),
            4 => Some(HashType::Sha512),
            _ => None,
        }
    }

    pub fn size(self) -> usize {
        match self {
            HashType::Sha256 | HashType::Sha512_256 => 32,
            HashType::Sha384 => 48,
            HashType::Sha512 => 64,
        }
    }

    pub fn digest(self, bytes: &[u8]) -> Vec<u8> {
        use sha2::Digest;
        match self {
            HashType::Sha256 => sha2::Sha256::digest(bytes).to_vec(),
            HashType::Sha512_256 => sha2::Sha512_256::digest(bytes).to_vec(),
            HashType::Sha384 => sha2::Sha384::digest(bytes).to_vec(),
            HashType::Sha512 => sha2::Sha512::digest(bytes).to_vec(),
        }
    }
}

/// A volume of a container.
pub struct Volume {
    /// The index in `nx_fs_oid`.
    pub index: usize,
    pub oid: u64,
    pub addr: u64,
    pub sb: Superblock,
    pub omap: Omap,
    /// The transaction its virtual objects are looked up as of: the
    /// checkpoint's, or a snapshot's ([`super::snapshot`]).
    pub xid: u64,
}

/// The volumes of the container: each entry of `nx_fs_oid` that is not
/// zero, looked up in the container's object map (page 27).
pub fn volumes(c: &Container<'_>) -> Result<Vec<Result<Volume, String>>, String> {
    let omap = c.omap(c.sb.omap_oid)?;
    let max = (c.sb.max_file_systems as usize).min(c.sb.fs_oid.len());
    Ok(c.sb.fs_oid[..max]
        .iter()
        .enumerate()
        .filter(|(_, oid)| **oid != 0)
        .map(|(index, oid)| open(c, &omap, index, *oid))
        .collect())
}

fn open(c: &Container<'_>, nx_omap: &Omap, index: usize, oid: u64) -> Result<Volume, String> {
    let (addr, bytes) = c.virtual_object(nx_omap, oid)?;
    let header = Header::read(&bytes)?;
    if header.kind() != OBJECT_TYPE_FS {
        return Err(fail(
            &rules::APFS_OBJECT,
            format!(
                "volume {oid} at block {addr} is of type {:#x}",
                header.kind()
            ),
        ));
    }
    if !object::checksum_ok(&bytes) {
        return Err(fail(
            &rules::OBJECT_CHECKSUM,
            format!("volume {oid} at block {addr}"),
        ));
    }
    let sb = Superblock::read(&bytes)?;
    if sb.magic != APFS_MAGIC {
        return Err(fail(
            &rules::APFS_MAGIC,
            format!("volume {oid} at block {addr}"),
        ));
    }
    let omap = c.omap(sb.omap_oid)?;
    Ok(Volume {
        index,
        oid,
        addr,
        sb,
        omap,
        xid: c.sb.header.xid,
    })
}

/// The object identifier and type of a record key (page 72).
pub fn key_id(key: &[u8]) -> (u64, u8) {
    let v = u64_at(key, 0);
    (v & OBJ_ID_MASK, (v >> OBJ_TYPE_SHIFT) as u8)
}

/// The name of a directory entry key, in the form of its volume (O4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrecName {
    /// The bytes of the name, its final null character included.
    pub name: Vec<u8>,
    /// The 22-bit hash of a hashed key.
    pub hash: Option<u32>,
}

/// The name of a directory entry key of a volume whose keys are `hashed`
/// or plain (O4), or why it does not have that form.
pub fn drec_name(key: &[u8], hashed: bool) -> Result<DrecName, String> {
    if hashed {
        if key.len() < 12 || (u32_at(key, 8) & J_DREC_LEN_MASK) as usize != key.len() - 12 {
            return Err(format!(
                "a hashed directory entry key of {} bytes whose length field does not agree",
                key.len()
            ));
        }
        Ok(DrecName {
            name: key[12..].to_vec(),
            hash: Some(u32_at(key, 8) >> J_DREC_HASH_SHIFT),
        })
    } else {
        if key.len() < 10 || usize::from(u16_at(key, 8)) != key.len() - 10 {
            return Err(format!(
                "a plain directory entry key of {} bytes whose length field does not agree",
                key.len()
            ));
        }
        Ok(DrecName {
            name: key[10..].to_vec(),
            hash: None,
        })
    }
}

/// The name an extended attribute key holds, its null character included.
pub fn xattr_name(key: &[u8]) -> Result<&[u8], String> {
    if key.len() < 10 || usize::from(u16_at(key, 8)) != key.len() - 10 {
        return Err("an extended attribute key whose name length is not its length".into());
    }
    Ok(&key[10..])
}

/// The order of file-system record keys (page 71): identifier, type, for
/// extended attributes and directory entries the name, and for file
/// extents, sibling links and file data hashes the second word. A hashed
/// directory entry key orders by its hash and then its name, as apfsck
/// compares them (`keycmp`, MQ13; O5).
fn fs_key_order_by(a: &[u8], b: &[u8], hashed: bool) -> Ordering {
    let (ka, kb) = (key_id(a), key_id(b));
    ka.cmp(&kb).then_with(|| match ka.1 {
        APFS_TYPE_XATTR => match (xattr_name(a), xattr_name(b)) {
            (Ok(x), Ok(y)) => x.cmp(y),
            _ => Ordering::Equal,
        },
        APFS_TYPE_DIR_REC => match (drec_name(a, hashed), drec_name(b, hashed)) {
            (Ok(x), Ok(y)) => x.hash.cmp(&y.hash).then_with(|| x.name.cmp(&y.name)),
            _ => Ordering::Equal,
        },
        // A file extent and a file data hash by the logical address, a
        // sibling link by its identifier: the second word as a number.
        APFS_TYPE_FILE_EXTENT | APFS_TYPE_SIBLING_LINK | APFS_TYPE_FILE_INFO
            if a.len() >= 16 && b.len() >= 16 =>
        {
            u64_at(a, 8).cmp(&u64_at(b, 8))
        }
        _ => Ordering::Equal,
    })
}

/// The order of the keys of the file extent tree (page 154): the stream's
/// identifier, then the logical address, each as a number.
pub fn fext_key_order(a: &[u8], b: &[u8]) -> Ordering {
    let words = |k: &[u8]| (k.len() >= 16).then(|| (u64_at(k, 0), u64_at(k, 8)));
    words(a).cmp(&words(b))
}

/// The order of the records of a volume with plain directory entry keys.
pub fn fs_key_order_plain(a: &[u8], b: &[u8]) -> Ordering {
    fs_key_order_by(a, b, false)
}

/// The order of the records of a volume with hashed directory entry keys.
pub fn fs_key_order_hashed(a: &[u8], b: &[u8]) -> Ordering {
    fs_key_order_by(a, b, true)
}

/// The order of the records of a volume whose keys are `hashed` or not.
pub fn fs_key_order(hashed: bool) -> fn(&[u8], &[u8]) -> Ordering {
    if hashed {
        fs_key_order_hashed
    } else {
        fs_key_order_plain
    }
}

/// The extended fields of an inode or a directory entry (pages 108 and
/// 109): their types, flags and data, and where the padded data ends,
/// counted as `xf_used_data` counts. Page 108 says that count includes the
/// array of x_field_t; every inode and directory entry of Apple's
/// containers counts the padded data alone (O7), and so does the reader.
/// The reader only asks that each field fit; the checker compares the end
/// with `xf_used_data`.
pub struct Xfields {
    pub fields: Vec<(u8, u8, Vec<u8>)>,
    pub used: usize,
    pub end: usize,
}

pub fn xfields(blob: &[u8]) -> Result<Xfields, String> {
    if blob.is_empty() {
        return Ok(Xfields {
            fields: Vec::new(),
            used: 0,
            end: 0,
        });
    }
    if blob.len() < 4 {
        return Err("an xf_blob_t shorter than its header".into());
    }
    let n = usize::from(u16_at(blob, 0));
    let used = usize::from(u16_at(blob, 2));
    let data = &blob[4..];
    let base = n * 4;
    if base + used > data.len() {
        return Err(format!(
            "{n} extended fields with {used} bytes of data do not fit {} bytes",
            data.len()
        ));
    }
    let mut rel = 0usize;
    let mut fields = Vec::with_capacity(n);
    for i in 0..n {
        let x_type = data[i * 4];
        let x_flags = data[i * 4 + 1];
        let size = usize::from(u16_at(data, i * 4 + 2));
        if rel + size > used {
            return Err(format!(
                "extended field {i} of {size} bytes runs past the {used} bytes of data"
            ));
        }
        let at = base + rel;
        fields.push((x_type, x_flags, data[at..at + size].to_vec()));
        rel = (rel + size).next_multiple_of(8);
    }
    Ok(Xfields {
        fields,
        used,
        end: rel,
    })
}

/// One record of the file-system tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub key: Vec<u8>,
    pub value: Option<Vec<u8>>,
}

impl Record {
    pub fn id(&self) -> (u64, u8) {
        key_id(&self.key)
    }
}

/// A record of the extent-reference tree: `j_phys_ext_key_t` and
/// `j_phys_ext_val_t` (page 103).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhysExtent {
    /// The first block, the key's identifier.
    pub addr: u64,
    pub blocks: u64,
    pub kind: u8,
    pub owner: u64,
    pub refcnt: u32,
}

impl PhysExtent {
    /// The record of `key` and `value`, or `None` when they do not have
    /// its type and sizes.
    pub fn read(key: &[u8], value: &[u8]) -> Option<PhysExtent> {
        let (addr, kind) = key_id(key);
        if key.len() != 8 || kind != APFS_TYPE_EXTENT || value.len() != PHYS_EXT_VAL_LEN {
            return None;
        }
        let len_and_kind = u64_at(value, 0);
        Some(PhysExtent {
            addr,
            blocks: len_and_kind & PEXT_LEN_MASK,
            kind: (len_and_kind >> PEXT_KIND_SHIFT) as u8,
            owner: u64_at(value, 8),
            refcnt: u32_at(value, 16),
        })
    }
}

/// A name and its bytes.
pub type NamedValue = (Vec<u8>, Vec<u8>);

/// An extended attribute's value (page 82): its bytes, or the data
/// stream that holds them: its identifier, and `size`, `alloced_size` and
/// `default_crypto_id` of its `j_dstream_t` (page 106).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum XattrData {
    Embedded(Vec<u8>),
    Stream {
        id: u64,
        size: u64,
        alloced: u64,
        default_crypto_id: u64,
    },
}

/// The value of an extended attribute record, or why it is not one:
/// exactly one of XATTR_DATA_EMBEDDED and XATTR_DATA_STREAM, an embedded
/// value of `xdata_len` bytes, a stream of `j_xattr_dstream_t`.
pub fn xattr_data(value: &[u8]) -> Result<XattrData, String> {
    if value.len() < 4 {
        return Err(format!(
            "an extended attribute value of {} bytes",
            value.len()
        ));
    }
    let flags = u16_at(value, 0);
    let len = usize::from(u16_at(value, 2));
    let data = &value[4..];
    match (
        flags & XATTR_DATA_STREAM != 0,
        flags & XATTR_DATA_EMBEDDED != 0,
    ) {
        (false, true) if len == data.len() => Ok(XattrData::Embedded(data.to_vec())),
        (true, false) if len == XATTR_DSTREAM_LEN && data.len() == XATTR_DSTREAM_LEN => {
            Ok(XattrData::Stream {
                id: u64_at(data, 0),
                size: u64_at(data, 8),
                alloced: u64_at(data, 16),
                default_crypto_id: u64_at(data, 24),
            })
        }
        _ => Err(format!(
            "flags {flags:#x}, xdata_len {len}, {} bytes of data",
            data.len()
        )),
    }
}

/// An inode: `j_inode_val_t` (page 74).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inode {
    pub id: u64,
    pub parent_id: u64,
    pub private_id: u64,
    pub internal_flags: u64,
    pub nchildren_or_nlink: i32,
    /// `j_inode_val_t.owner` and `group` (page 74).
    pub owner: u32,
    pub group: u32,
    pub mode: u16,
    /// `bsd_flags` of `j_inode_val_t` (page 74): the flags of chflags(2).
    pub bsd_flags: u32,
    /// `j_dstream_t.size` and `alloced_size` of INO_EXT_TYPE_DSTREAM.
    pub dstream: Option<(u64, u64)>,
    /// `j_dstream_t.default_crypto_id` of the same field (page 107).
    pub default_crypto_id: Option<u64>,
    /// INO_EXT_TYPE_NAME, its null character included.
    pub name: Option<Vec<u8>>,
    /// The identifier INO_EXT_TYPE_DIR_STATS_KEY holds.
    pub dir_stats: Option<u64>,
}

impl Inode {
    pub fn read(id: u64, value: &[u8]) -> Result<Inode, String> {
        if value.len() < INODE_VAL_LEN {
            return Err(format!("inode {id}: a value of {} bytes", value.len()));
        }
        let fields = xfields(&value[INODE_VAL_LEN..]).map_err(|e| format!("inode {id}: {e}"))?;
        let dstream = fields
            .fields
            .iter()
            .find(|(t, _, _)| *t == INO_EXT_TYPE_DSTREAM)
            .map(|(_, _, d)| {
                if d.len() < DSTREAM_LEN {
                    Err(format!(
                        "inode {id}: a data stream field of {} bytes",
                        d.len()
                    ))
                } else {
                    Ok((u64_at(d, 0), u64_at(d, 8), u64_at(d, 16)))
                }
            })
            .transpose()?;
        let field = |t: u8| fields.fields.iter().find(|(x, _, _)| *x == t);
        let name = field(INO_EXT_TYPE_NAME).map(|(_, _, d)| d.clone());
        let dir_stats = field(INO_EXT_TYPE_DIR_STATS_KEY)
            .map(|(_, _, d)| {
                if d.len() < 8 {
                    Err(format!(
                        "inode {id}: a directory stats field of {} bytes",
                        d.len()
                    ))
                } else {
                    Ok(u64_at(d, 0))
                }
            })
            .transpose()?;
        Ok(Inode {
            id,
            parent_id: u64_at(value, 0),
            private_id: u64_at(value, 8),
            internal_flags: u64_at(value, 48),
            nchildren_or_nlink: u32_at(value, 56) as i32,
            owner: u32_at(value, 72),
            group: u32_at(value, 76),
            mode: u16_at(value, 80),
            bsd_flags: u32_at(value, 68),
            dstream: dstream.map(|d| (d.0, d.1)),
            default_crypto_id: dstream.map(|d| d.2),
            name,
            dir_stats,
        })
    }

    pub fn is_dir(&self) -> bool {
        self.mode & S_IFMT == S_IFDIR
    }
}

impl Volume {
    /// The storage of a tree whose type the volume names (O10).
    pub(crate) fn storage(type_and_flags: u32) -> Storage {
        Storage::of(type_and_flags).unwrap_or(Storage::Virtual)
    }

    /// The object map that a tree of `storage` finds its nodes through.
    pub(crate) fn omap_for(&self, storage: Storage) -> Option<&Omap> {
        (storage == Storage::Virtual).then_some(&self.omap)
    }

    /// The root of the file-system tree: address and bytes.
    pub fn fs_root(&self, c: &Container<'_>) -> Result<(u64, Vec<u8>), String> {
        let storage = Self::storage(self.sb.root_tree_type);
        c.tree_root_at(
            self.sb.root_tree_oid,
            storage,
            self.omap_for(storage),
            self.xid,
        )
    }

    /// The loader for the nodes of a tree of the volume.
    pub fn loader<'a>(
        &'a self,
        c: &'a Container<'_>,
        tree_type: u32,
        root: &[u8],
    ) -> Box<btree::Loader<'a>> {
        let storage = Self::storage(tree_type);
        // A node links its children by the storage the tree's flags name
        // (page 130), the same as the volume names for the root here.
        c.loader_at(
            storage,
            self.omap_for(storage),
            Container::node_size(root),
            self.xid,
        )
    }

    /// The loader for the nodes of the file-system tree. In a sealed
    /// volume a parent's binv_child_oid is the child's identifier less the
    /// identifier of the root node, apfs_root_tree_oid: page 127 calls it
    /// the child's identifier, and every hashed parent of Apple's sealed
    /// volumes holds the difference (O21).
    pub fn fs_loader<'a>(&'a self, c: &'a Container<'_>, root: &[u8]) -> Box<btree::Loader<'a>> {
        let inner = self.loader(c, self.sb.root_tree_type, root);
        if !self.sb.sealed() {
            return inner;
        }
        let base = self.sb.root_tree_oid;
        Box::new(move |oid| {
            let oid = oid
                .checked_add(base)
                .ok_or_else(|| format!("a child offset {oid} past the last identifier"))?;
            inner(oid)
        })
    }

    /// The records of the file-system tree whose keys `cmp` calls
    /// `Equal`.
    pub fn records(
        &self,
        c: &Container<'_>,
        cmp: &dyn Fn(&[u8]) -> Ordering,
    ) -> Result<Vec<Record>, String> {
        let (addr, root) = self.fs_root(c)?;
        let load = self.fs_loader(c, &root);
        // A zeroed leaf parses as an empty directory. Check Preboot nodes
        // before trusting a negative lookup, including the root itself.
        let check = |bytes: &[u8]| {
            if self.sb.role == APFS_VOL_ROLE_PREBOOT && !object::checksum_ok(bytes) {
                return Err("invalid Preboot file-system node checksum".to_string());
            }
            Ok(())
        };
        check(&root)?;
        let checked_load = |oid| {
            let (addr, bytes) = load(oid)?;
            check(&bytes)?;
            Ok((addr, bytes))
        };
        let mut out = Vec::new();
        btree::range(addr, root, &checked_load, cmp, &mut |e| {
            out.push(Record {
                key: e.key.clone(),
                value: e.value.clone(),
            });
            Ok(out.len() < 1 << 20)
        })?;
        Ok(out)
    }

    /// The records of object `id` of type `kind`.
    pub fn records_of(&self, c: &Container<'_>, id: u64, kind: u8) -> Result<Vec<Record>, String> {
        self.records(c, &|key| key_id(key).cmp(&(id, kind)))
    }

    pub fn inode(&self, c: &Container<'_>, id: u64) -> Result<Inode, String> {
        let records = self.records_of(c, id, APFS_TYPE_INODE)?;
        let value = records
            .first()
            .and_then(|r| r.value.as_ref())
            .ok_or_else(|| format!("no inode {id}"))?;
        Inode::read(id, value)
    }

    /// The inode number of the root directory. Page 96 adds
    /// UNIFIED_ID_SPACE_MARK to it on the system volume of a volume group;
    /// Apple's system volumes keep ROOT_DIR_INO_NUM (O22). The reader
    /// takes ROOT_DIR_INO_NUM, and the marked number only when the volume
    /// has no inode 2 and is the system volume of a group.
    pub fn root_dir(&self, c: &Container<'_>) -> u64 {
        let marked = self.sb.features & APFS_FEATURE_VOLGRP_SYSTEM_INO_SPACE != 0
            && self.sb.role == APFS_VOL_ROLE_SYSTEM;
        if marked && self.inode(c, ROOT_DIR_INO_NUM).is_err() {
            ROOT_DIR_INO_NUM + UNIFIED_ID_SPACE_MARK
        } else {
            ROOT_DIR_INO_NUM
        }
    }

    /// The inode that a directory entry named `name` in `dir` points at.
    /// On a volume with hashed keys a name matches as the hash takes it:
    /// normalized, and folded on a case-insensitive volume (page 69).
    pub fn child(&self, c: &Container<'_>, dir: u64, name: &str) -> Result<u64, String> {
        self.find_child(c, dir, name)?
            .ok_or_else(|| format!("no entry {name} in directory {dir}"))
    }

    /// Only a successful search with no matching entry gives `None`.
    pub(super) fn find_child(
        &self,
        c: &Container<'_>,
        dir: u64,
        name: &str,
    ) -> Result<Option<u64>, String> {
        let mut want = name.as_bytes().to_vec();
        want.push(0);
        let hashed = self.sb.hashed_names();
        let fold = self.sb.case_insensitive();
        let normal = hashed.then(|| super::unicode::normalize(name, fold));
        for r in self.records_of(c, dir, APFS_TYPE_DIR_REC)? {
            let found = drec_name(&r.key, hashed)?.name;
            let same = found == want
                || normal.as_ref().is_some_and(|n| {
                    found
                        .strip_suffix(&[0])
                        .and_then(|f| std::str::from_utf8(f).ok())
                        .is_some_and(|f| super::unicode::normalize(f, fold) == *n)
                });
            if same {
                let value = r.value.as_ref().filter(|v| v.len() >= DREC_VAL_LEN);
                return value
                    .map(|v| Some(u64_at(v, 0)))
                    .ok_or_else(|| format!("the entry {name} has no value"));
            }
        }
        Ok(None)
    }

    /// The entries of the directory `dir`: each name, without its null
    /// character, and the inode it points at, in the tree's order.
    pub fn entries(&self, c: &Container<'_>, dir: u64) -> Result<Vec<(String, u64)>, String> {
        let hashed = self.sb.hashed_names();
        let mut out = Vec::new();
        for r in self.records_of(c, dir, APFS_TYPE_DIR_REC)? {
            let found = drec_name(&r.key, hashed)?.name;
            let name = found
                .strip_suffix(&[0])
                .and_then(|n| std::str::from_utf8(n).ok())
                .ok_or_else(|| {
                    format!("an entry of directory {dir} with a name that is not text")
                })?;
            let id = r
                .value
                .as_ref()
                .filter(|v| v.len() >= DREC_VAL_LEN)
                .map(|v| u64_at(v, 0))
                .ok_or_else(|| format!("the entry {name} has no value"))?;
            out.push((name.to_string(), id));
        }
        Ok(out)
    }

    /// The inode at `path`, its parts separated by `/`, from the root.
    pub fn lookup(&self, c: &Container<'_>, path: &str) -> Result<u64, String> {
        let mut at = self.root_dir(c);
        for part in path.split('/').filter(|p| !p.is_empty()) {
            at = self.child(c, at, part)?;
        }
        Ok(at)
    }

    /// The extents of the data stream `private_id`, as (logical address,
    /// length in bytes, physical block), from the records of the tree or,
    /// when it has none, from the file extent tree (O18). Sorted by
    /// logical address (O14).
    pub fn extents(
        &self,
        c: &Container<'_>,
        private_id: u64,
    ) -> Result<Vec<(u64, u64, u64)>, String> {
        let mut out: Vec<(u64, u64, u64)> = self
            .records_of(c, private_id, APFS_TYPE_FILE_EXTENT)?
            .iter()
            .filter_map(|r| {
                let v = r
                    .value
                    .as_ref()
                    .filter(|v| v.len() >= 16 && r.key.len() >= 16)?;
                Some((
                    u64_at(&r.key, 8),
                    u64_at(v, 0) & J_FILE_EXTENT_LEN_MASK,
                    u64_at(v, 8),
                ))
            })
            .collect();
        if out.is_empty() && self.sb.fext_tree_oid != 0 {
            let storage = Self::storage(self.sb.fext_tree_type);
            let (addr, root) =
                c.tree_root(self.sb.fext_tree_oid, storage, self.omap_for(storage))?;
            let load = self.loader(c, self.sb.fext_tree_type, &root);
            btree::walk(addr, root, &*load, &mut |visit| {
                if visit.node.level == 0 {
                    for e in visit.entries {
                        if let Some(v) = &e.value
                            && u64_at(&e.key, 0) == private_id
                        {
                            out.push((
                                u64_at(&e.key, 8),
                                u64_at(v, 0) & J_FILE_EXTENT_LEN_MASK,
                                u64_at(v, 8),
                            ));
                        }
                    }
                }
                Ok(())
            })?;
        }
        out.sort();
        Ok(out)
    }

    /// The data of the file at inode `id`, at most [`MAX_FILE`] bytes.
    pub fn read_file(&self, c: &Container<'_>, id: u64) -> Result<Vec<u8>, String> {
        let inode = self.inode(c, id)?;
        if inode.mode & S_IFMT != S_IFREG {
            return Err(format!("inode {id} is not a regular file"));
        }
        let (size, _) = inode.dstream.unwrap_or((0, 0));
        self.read_stream(c, inode.private_id, size)
    }

    /// The first `size` bytes of the data stream `id`, at most
    /// [`MAX_FILE`]; a hole and a place no extent covers read as zeros.
    pub fn read_stream(&self, c: &Container<'_>, id: u64, size: u64) -> Result<Vec<u8>, String> {
        if size > MAX_FILE {
            return Err(format!(
                "a file of {size} bytes is larger than the reader reads"
            ));
        }
        let mut data = vec![0u8; size as usize];
        let bs = u64::from(c.block_size);
        for (logical, len, phys) in self.extents(c, id)? {
            if logical >= size || phys == 0 {
                continue;
            }
            let take = len.min(size - logical);
            // An extent longer than the reader reads in one piece is read
            // in pieces of whole blocks.
            let piece = super::container::MAX_OBJECT / bs * bs;
            let mut done = 0u64;
            while done < take {
                let n = piece.min(take - done);
                let at = phys
                    .checked_add(done / bs)
                    .ok_or_else(|| format!("an extent at block {phys} is past any container"))?;
                let bytes = c.bytes(at, n.div_ceil(bs) * bs)?;
                let (from, to) = ((logical + done) as usize, (logical + done + n) as usize);
                data[from..to].copy_from_slice(&bytes[..n as usize]);
                done += n;
            }
        }
        Ok(data)
    }

    /// The extended attributes of object `id`, each its name without the
    /// null character and its value, embedded or read from its stream.
    pub fn xattrs(&self, c: &Container<'_>, id: u64) -> Result<Vec<NamedValue>, String> {
        let mut out = Vec::new();
        for r in self.records_of(c, id, APFS_TYPE_XATTR)? {
            let name = xattr_name(&r.key)?;
            let name = name.strip_suffix(&[0]).unwrap_or(name).to_vec();
            let value = r
                .value
                .as_deref()
                .ok_or_else(|| format!("the extended attribute {name:?} has no value"))?;
            let data = match xattr_data(value).map_err(|e| format!("inode {id}: {e}"))? {
                XattrData::Embedded(d) => d,
                XattrData::Stream { id: s, size, .. } => self.read_stream(c, s, size)?,
            };
            out.push((name, data));
        }
        Ok(out)
    }

    /// The records of the extent-reference tree (page 103), in key order;
    /// none when the volume names no tree.
    pub fn phys_extents(&self, c: &Container<'_>) -> Result<Vec<PhysExtent>, String> {
        if self.sb.extentref_tree_oid == 0 {
            return Ok(Vec::new());
        }
        let storage = Self::storage(self.sb.extentref_tree_type);
        let (addr, root) =
            c.tree_root(self.sb.extentref_tree_oid, storage, self.omap_for(storage))?;
        let load = self.loader(c, self.sb.extentref_tree_type, &root);
        let mut out = Vec::new();
        btree::walk(addr, root, &*load, &mut |visit| {
            if visit.node.level == 0 {
                for e in visit.entries {
                    let v = e.value.as_deref().unwrap_or(&[]);
                    out.push(PhysExtent::read(&e.key, v).ok_or_else(|| {
                        format!(
                            "an extent-reference record of {} and {} bytes",
                            e.key.len(),
                            v.len()
                        )
                    })?);
                }
            }
            Ok(())
        })?;
        Ok(out)
    }

    /// The integrity metadata of a sealed volume (page 150).
    pub fn integrity(&self, c: &Container<'_>) -> Result<Integrity, String> {
        let (addr, bytes) = c.virtual_object(&self.omap, self.sb.integrity_meta_oid)?;
        let header = Header::read(&bytes)?;
        if header.kind() != OBJECT_TYPE_INTEGRITY_META {
            return Err(fail(
                &rules::INTEGRITY_META,
                format!("the object at block {addr} is of type {:#x}", header.kind()),
            ));
        }
        if !object::checksum_ok(&bytes) {
            return Err(fail(
                &rules::OBJECT_CHECKSUM,
                format!("the integrity metadata at block {addr}"),
            ));
        }
        let hash_type = u32_at(&bytes, 40);
        let root_hash_offset = u32_at(&bytes, 44);
        let root_hash = HashType::of(hash_type).and_then(|t| {
            let at = root_hash_offset as usize;
            bytes.get(at..at.checked_add(t.size())?).map(<[u8]>::to_vec)
        });
        Ok(Integrity {
            addr,
            header,
            version: u32_at(&bytes, 32),
            flags: u32_at(&bytes, 36),
            hash_type,
            root_hash_offset,
            broken_xid: u64_at(&bytes, 48),
            root_hash,
        })
    }
}

/// CRC-32C (the Castagnoli polynomial, reflected), as page 79 names it
/// for the name hash.
pub fn crc32c(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for b in bytes {
        crc ^= u32::from(*b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0x82f6_3b78
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// The hash of a name, its null character included, on a volume that is
/// case-insensitive or not (page 79, O6): `None` for a name that is not
/// null-terminated UTF-8.
pub fn name_hash(name_with_nul: &[u8], case_insensitive: bool) -> Option<u32> {
    let text = std::str::from_utf8(name_with_nul.strip_suffix(&[0])?).ok()?;
    Some(super::unicode::hash(text, case_insensitive))
}
