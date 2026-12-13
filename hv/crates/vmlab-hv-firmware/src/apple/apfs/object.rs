//! The object header that every container object begins with (the
//! reference, pages 10 to 21), its checksum, and the object types.

use super::{u32_at, u64_at};

/// The size of `obj_phys_t` (page 10).
pub const HEADER_LEN: usize = 32;

pub const OBJECT_TYPE_MASK: u32 = 0x0000_ffff;
pub const OBJ_STORAGETYPE_MASK: u32 = 0xc000_0000;
pub const OBJECT_TYPE_FLAGS_DEFINED_MASK: u32 = 0xf800_0000;

pub const OBJ_VIRTUAL: u32 = 0;
pub const OBJ_EPHEMERAL: u32 = 0x8000_0000;
pub const OBJ_PHYSICAL: u32 = 0x4000_0000;
pub const OBJ_NOHEADER: u32 = 0x2000_0000;
pub const OBJ_ENCRYPTED: u32 = 0x1000_0000;
pub const OBJ_NONPERSISTENT: u32 = 0x0800_0000;

pub const OBJECT_TYPE_NX_SUPERBLOCK: u32 = 0x01;
pub const OBJECT_TYPE_BTREE: u32 = 0x02;
pub const OBJECT_TYPE_BTREE_NODE: u32 = 0x03;
pub const OBJECT_TYPE_SPACEMAN: u32 = 0x05;
pub const OBJECT_TYPE_OMAP: u32 = 0x0b;
pub const OBJECT_TYPE_CHECKPOINT_MAP: u32 = 0x0c;
pub const OBJECT_TYPE_FS: u32 = 0x0d;
pub const OBJECT_TYPE_FSTREE: u32 = 0x0e;
pub const OBJECT_TYPE_BLOCKREFTREE: u32 = 0x0f;
pub const OBJECT_TYPE_SNAPMETATREE: u32 = 0x10;
pub const OBJECT_TYPE_NX_REAPER: u32 = 0x11;
pub const OBJECT_TYPE_OMAP_SNAPSHOT: u32 = 0x13;
pub const OBJECT_TYPE_EFI_JUMPSTART: u32 = 0x14;
pub const OBJECT_TYPE_SNAP_META_EXT: u32 = 0x1d;
pub const OBJECT_TYPE_INTEGRITY_META: u32 = 0x1e;
pub const OBJECT_TYPE_FEXT_TREE: u32 = 0x1f;
pub const OBJECT_TYPE_TEST: u32 = 0xff;

/// `OID_NX_SUPERBLOCK` and `OID_RESERVED_COUNT` (pages 12 and 13).
pub const OID_NX_SUPERBLOCK: u64 = 1;
pub const OID_RESERVED_COUNT: u64 = 1024;

/// How an object is stored (page 20).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Storage {
    Virtual,
    Ephemeral,
    Physical,
}

impl Storage {
    /// The storage that the flags of a type name, or `None` when both
    /// flags are set, which page 20 calls invalid.
    pub fn of(type_and_flags: u32) -> Option<Storage> {
        match type_and_flags & OBJ_STORAGETYPE_MASK {
            OBJ_VIRTUAL => Some(Storage::Virtual),
            OBJ_EPHEMERAL => Some(Storage::Ephemeral),
            OBJ_PHYSICAL => Some(Storage::Physical),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Storage::Virtual => "virtual",
            Storage::Ephemeral => "ephemeral",
            Storage::Physical => "physical",
        }
    }
}

/// `obj_phys_t` as the reader finds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub cksum: u64,
    pub oid: u64,
    pub xid: u64,
    pub type_and_flags: u32,
    pub subtype: u32,
}

impl Header {
    pub fn read(object: &[u8]) -> Result<Header, String> {
        if object.len() < HEADER_LEN {
            return Err(format!(
                "an object of {} bytes is shorter than its header",
                object.len()
            ));
        }
        Ok(Header {
            cksum: u64_at(object, 0),
            oid: u64_at(object, 8),
            xid: u64_at(object, 16),
            type_and_flags: u32_at(object, 24),
            subtype: u32_at(object, 28),
        })
    }

    /// The low 16 bits: the type (page 11).
    pub fn kind(&self) -> u32 {
        self.type_and_flags & OBJECT_TYPE_MASK
    }

    pub fn storage(&self) -> Option<Storage> {
        Storage::of(self.type_and_flags)
    }
}

/// The checksum of an object as it is stored in `o_cksum` (O1 of
/// [`super::OPEN`]): Fletcher's check value over the object's 32-bit
/// little-endian words after the checksum field, modulus 2^32-1, so that
/// the sums over the words followed by the check value are zero. `None`
/// when the object is not a whole number of words.
pub fn fletcher64(object: &[u8]) -> Option<u64> {
    const M: u64 = 0xffff_ffff;
    if object.len() < HEADER_LEN || !object.len().is_multiple_of(4) {
        return None;
    }
    let (mut s1, mut s2) = (0u64, 0u64);
    for word in object[8..].as_chunks::<4>().0 {
        s1 = (s1 + u64::from(u32::from_le_bytes([word[0], word[1], word[2], word[3]]))) % M;
        s2 = (s2 + s1) % M;
    }
    let c1 = M - ((s1 + s2) % M);
    let c2 = M - ((s1 + c1) % M);
    Some((c2 << 32) | c1)
}

/// The stored checksum of `object` is the one [`fletcher64`] computes.
pub fn checksum_ok(object: &[u8]) -> bool {
    fletcher64(object).is_some_and(|sum| sum == u64_at(object, 0))
}

/// Write the checksum of `object` into its header.
pub fn seal_checksum(object: &mut [u8]) {
    if let Some(sum) = fletcher64(object) {
        object[..8].copy_from_slice(&sum.to_le_bytes());
    }
}
