//! The snapshots of a volume (AW8; card MC12c-w3): the snapshot metadata
//! tree's two records (the reference, pages 117 to 120), the object map's
//! snapshot tree (pages 44, 45, 47 and 49), the fields of the volume
//! superblock that name them (pages 55, 56 and 59), and a view of a volume
//! as of one of its snapshots.
//!
//! The reference gives these as layouts: `inum`, `snap_meta_ext_t` and
//! `snap_meta_ext_obj_phys_t` have "No overview available", and it names
//! no rule of what a snapshot holds. By MQ13 the rules come from
//! apfsprogs (`apfsck/snapshot.c`, `apfsck/key.c`, `apfsck/super.c`,
//! `apfsck/btree.c`) and linux-apfs-rw (`snapshot.c`), read for facts and
//! not copied; each fact is a line of [`FACTS`], and each rule of the
//! checker that rests on one names it. Where no text gives a value, the
//! place is a line of [`super::OPEN`].
//!
//! The form, from N1 to N4: a snapshot taken in transaction `x` is one
//! metadata record with key `x` and one name record in the volume's
//! snapshot metadata tree, a physical copy of the volume superblock
//! (`sblock_oid`), the extent-reference tree the volume had (page 55),
//! and one record with key `x` in the snapshot tree of the volume's object
//! map. A virtual object of the snapshot is the object map's mapping of it
//! as of `x` (page 44).

use std::collections::HashSet;

use super::btree;
use super::check::{fail, rules};
use super::container::Container;
use super::object::{self, Header, OBJECT_TYPE_FS, Storage};
use super::volume::{
    APFS_MAGIC, APFS_TYPE_SNAP_METADATA, APFS_TYPE_SNAP_NAME, OBJ_ID_MASK, PhysExtent, Superblock,
    Volume, key_id,
};
use super::{u16_at, u32_at, u64_at};

/// The size of `j_snap_metadata_val_t` before its name (page 117).
pub const SNAP_META_VAL_LEN: usize = 50;
/// The size of `j_snap_name_key_t` before its name (page 119).
pub const SNAP_NAME_KEY_LEN: usize = 10;
/// The size of `j_snap_name_val_t` (page 119).
pub const SNAP_NAME_VAL_LEN: usize = 8;
/// The identifier of every snapshot name key: page 119 says `~0ULL`,
/// which `obj_id_and_type` holds as its 60 bits (O42, N5).
pub const SNAP_NAME_OID: u64 = OBJ_ID_MASK;
/// The longest name, its null character included (N5).
pub const SNAP_NAME_MAX: usize = 256;
/// `snap_meta_flags` (page 119).
pub const SNAP_META_PENDING_DATALESS: u32 = 0x1;
pub const SNAP_META_MERGE_IN_PROGRESS: u32 = 0x2;
pub const SNAP_META_FLAGS: u32 = SNAP_META_PENDING_DATALESS | SNAP_META_MERGE_IN_PROGRESS;
/// The size of `omap_snapshot_t` (page 47) and of its key, a transaction.
pub const OMAP_SNAPSHOT_LEN: usize = 16;
pub const OMAP_SNAPSHOT_KEY_LEN: usize = 8;
/// The snapshot flags of page 49.
pub const OMAP_SNAPSHOT_DELETED: u32 = 0x1;
pub const OMAP_SNAPSHOT_REVERTED: u32 = 0x2;
pub const OMAP_SNAPSHOT_FLAGS: u32 = OMAP_SNAPSHOT_DELETED | OMAP_SNAPSHOT_REVERTED;
/// Where `apfs_num_snapshots` (page 56) and `apfs_snap_meta_ext_oid`
/// (page 59) lie in the volume superblock.
pub const NUM_SNAPSHOTS_AT: usize = 216;
pub const SNAP_META_EXT_OID_AT: usize = 1000;

/// The facts of the open implementations the snapshot rules come from
/// (MQ13). Each names the file and the function it was read in.
pub const FACTS: &[&str] = &[
    "N1 linux-apfs-rw snapshot.c, apfs_create_superblock_snapshot: the snapshot's volume superblock is a copy of the volume's in a block of its own, a physical object (OBJ_PHYSICAL | OBJECT_TYPE_FS) whose identifier is that block, with apfs_omap_oid, apfs_extentref_tree_oid and apfs_snap_meta_tree_oid zero; apfsck snapshot.c, check_snapshot, refuses a snapshot superblock that sets any of the three",
    "N2 linux-apfs-rw snapshot.c, apfs_create_snap_metadata_rec: the metadata key's identifier is the transaction the snapshot is taken in; extentref_tree_oid and extentref_tree_type are the volume's tree of that moment, change_time is create_time, flags are zero, and inum is the volume's apfs_next_obj_id, which then grows by one; apfsck snapshot.c, check_snapshot and parse_snap_metadata_record: inum is not zero and is no inode's number",
    "N3 linux-apfs-rw snapshot.c, apfs_create_new_extentref_tree and apfs_do_ioc_take_snapshot: after the snapshot the volume has a new empty extent-reference tree, as page 55 says, and apfs_num_snapshots grows by one; the copy of N1 is taken before, so it counts the snapshots before this one",
    "N4 linux-apfs-rw snapshot.c, apfs_update_omap_snapshots: the volume's object map counts the snapshot in om_snap_count, names its transaction in om_most_recent_snap, and holds a record with that key in its snapshot tree, a physical tree of subtype OBJECT_TYPE_OMAP_SNAPSHOT made when the first snapshot is taken; apfsck btree.c: that tree's keys and values are of fixed size, 8 and 16 bytes, and om_snap_count and om_most_recent_snap match its keys; apfsck snapshot.c, parse_omap_snap_record: a key is a nonzero transaction not past the checkpoint's, oms_pad and oms_oid are zero",
    "N5 apfsck key.c, read_snap_key and read_snap_name_key: a metadata key is the 8 bytes of j_key_t; a name key's identifier is ~0 masked to OBJ_ID_MASK, its name null-terminated, name_len counts the null, is at most 256, and the key is exactly as long as its name; apfsck snapshot.c: a name value is 8 bytes, a metadata value is j_snap_metadata_val_t and its null-terminated name, which name_len counts",
    "N6 apfsck snapshot.c, free_snap and parse_snap_name_record: each snapshot has exactly one metadata record, one name record of the same name naming its transaction, and one record in the object map's snapshot tree; apfsck super.c, check_volume_super: apfs_num_snapshots counts the metadata records",
    "N7 apfsck super.c: apfs_extentref_tree_type, apfs_snap_meta_tree_type and a snapshot's extentref_tree_type are OBJ_PHYSICAL | OBJECT_TYPE_BTREE, and om_snapshot_tree_type is OBJ_PHYSICAL | OBJECT_TYPE_BTREE; apfsck btree.c: the snapshot metadata tree's nodes are of subtype OBJECT_TYPE_SNAPMETATREE and its keys of no fixed size",
    "N8 apfsck super.c, check_snap_meta_ext: apfs_snap_meta_ext_oid may be zero (older implementations do not set it, and linux-apfs-rw does not), and is nonzero only on a volume with snapshots",
];

/// One snapshot metadata record (pages 117 and 118).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapMeta {
    /// The key's identifier: the snapshot's transaction.
    pub xid: u64,
    pub extentref_tree_oid: u64,
    pub sblock_oid: u64,
    pub create_time: u64,
    pub change_time: u64,
    pub inum: u64,
    pub extentref_tree_type: u32,
    pub flags: u32,
    /// The name without its null character.
    pub name: String,
}

/// One record of the snapshot metadata tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SnapRecord {
    Meta(SnapMeta),
    /// A name record: the name without its null character, and the
    /// transaction it names.
    Name {
        name: String,
        xid: u64,
    },
}

/// A name of `bytes` that ends in its only null character and that
/// `name_len` counts, as UTF-8.
fn name(bytes: &[u8], name_len: usize) -> Result<String, String> {
    if name_len == 0 || bytes.len() != name_len || name_len > SNAP_NAME_MAX {
        return Err(format!(
            "a name of {} bytes, name_len {name_len}",
            bytes.len()
        ));
    }
    let text = bytes
        .strip_suffix(&[0])
        .filter(|t| !t.contains(&0))
        .ok_or("a name that is not null-terminated, or with a null inside")?;
    String::from_utf8(text.to_vec()).map_err(|_| "a name that is not UTF-8".to_string())
}

/// Read one record of the snapshot metadata tree, or refuse it by the
/// rule it breaks (N5).
pub fn record(key: &[u8], value: &[u8]) -> Result<SnapRecord, String> {
    let (id, kind) = key_id(key);
    match kind {
        APFS_TYPE_SNAP_METADATA => {
            let bad = |why: String| fail(&rules::SNAP_METADATA, format!("snapshot {id}: {why}"));
            if key.len() != 8 {
                return Err(bad(format!("a key of {} bytes", key.len())));
            }
            if value.len() < SNAP_META_VAL_LEN {
                return Err(bad(format!("a value of {} bytes", value.len())));
            }
            let name_len = usize::from(u16_at(value, 48));
            let name = name(&value[SNAP_META_VAL_LEN..], name_len).map_err(bad)?;
            Ok(SnapRecord::Meta(SnapMeta {
                xid: id,
                extentref_tree_oid: u64_at(value, 0),
                sblock_oid: u64_at(value, 8),
                create_time: u64_at(value, 16),
                change_time: u64_at(value, 24),
                inum: u64_at(value, 32),
                extentref_tree_type: u32_at(value, 40),
                flags: u32_at(value, 44),
                name,
            }))
        }
        APFS_TYPE_SNAP_NAME => {
            let bad = |why: String| fail(&rules::SNAP_NAME, why);
            if id != SNAP_NAME_OID {
                return Err(bad(format!("a name key of the identifier {id:#x}")));
            }
            if key.len() < SNAP_NAME_KEY_LEN {
                return Err(bad(format!("a name key of {} bytes", key.len())));
            }
            let name_len = usize::from(u16_at(key, 8));
            let name = name(&key[SNAP_NAME_KEY_LEN..], name_len).map_err(bad)?;
            if value.len() != SNAP_NAME_VAL_LEN {
                return Err(bad(format!(
                    "the name {name:?} with a value of {} bytes",
                    value.len()
                )));
            }
            Ok(SnapRecord::Name {
                name,
                xid: u64_at(value, 0),
            })
        }
        _ => Err(fail(
            &rules::SNAP_META_TREE,
            format!("a record of type {kind} in the snapshot metadata tree"),
        )),
    }
}

impl Volume {
    /// The records of the volume's snapshot metadata tree, in tree order;
    /// none when the volume names no tree.
    pub fn snap_records(&self, c: &Container<'_>) -> Result<Vec<SnapRecord>, String> {
        if self.sb.snap_meta_tree_oid == 0 {
            return Ok(Vec::new());
        }
        // Page 55 calls the tree virtual and the volume names it physical
        // (N7); the reader takes the storage the volume names (O41).
        let storage = Self::storage(self.sb.snap_meta_tree_type);
        let omap = self.omap_for(storage);
        let (addr, root) = c.tree_root(self.sb.snap_meta_tree_oid, storage, omap)?;
        let load = c.loader(storage, omap, Container::node_size(&root));
        let mut out = Vec::new();
        btree::walk(addr, root, &*load, &mut |visit| {
            if visit.node.level == 0 {
                for e in visit.entries {
                    let value = e.value.as_deref().unwrap_or(&[]);
                    out.push(record(&e.key, value)?);
                }
            }
            Ok(())
        })?;
        Ok(out)
    }

    /// The volume's snapshots: its metadata records, oldest first.
    pub fn snapshots(&self, c: &Container<'_>) -> Result<Vec<SnapMeta>, String> {
        Ok(self
            .snap_records(c)?
            .into_iter()
            .filter_map(|r| match r {
                SnapRecord::Meta(m) => Some(m),
                SnapRecord::Name { .. } => None,
            })
            .collect())
    }

    /// The snapshot named `name`, by its name record (page 119).
    pub fn snapshot_named(&self, c: &Container<'_>, name: &str) -> Result<SnapMeta, String> {
        let records = self.snap_records(c)?;
        let xid = records
            .iter()
            .find_map(|r| match r {
                SnapRecord::Name { name: n, xid } if n == name => Some(*xid),
                _ => None,
            })
            .ok_or_else(|| format!("no snapshot named {name:?}"))?;
        records
            .into_iter()
            .find_map(|r| match r {
                SnapRecord::Meta(m) if m.xid == xid => Some(m),
                _ => None,
            })
            .ok_or_else(|| {
                fail(
                    &rules::SNAP_NAME,
                    format!(
                        "the name {name:?} names transaction {xid}, which has no metadata record"
                    ),
                )
            })
    }

    /// The physical extents in the extent-reference trees that the volume's
    /// snapshots took (N2, N3), without those in the volume's own
    /// ([`Volume::phys_extents`]). A tree that cannot be read has none here.
    pub fn snapshot_extents(&self, c: &Container<'_>) -> Vec<PhysExtent> {
        let mut seen = HashSet::from([self.sb.extentref_tree_oid]);
        let mut out = Vec::new();
        for s in self.snapshots(c).unwrap_or_default() {
            if !seen.insert(s.extentref_tree_oid) {
                continue;
            }
            let took = Volume {
                sb: Superblock {
                    extentref_tree_oid: s.extentref_tree_oid,
                    extentref_tree_type: s.extentref_tree_type,
                    ..self.sb.clone()
                },
                omap: self.omap.clone(),
                ..*self
            };
            out.extend(took.phys_extents(c).unwrap_or_default());
        }
        out
    }

    /// The volume as of snapshot `snap`: its superblock is the snapshot's
    /// copy (N1), its virtual objects the object map's as of the
    /// snapshot's transaction (page 44).
    pub fn at_snapshot(&self, c: &Container<'_>, snap: &SnapMeta) -> Result<Volume, String> {
        let addr = snap.sblock_oid;
        let what = format!("the superblock of snapshot {:?} at block {addr}", snap.name);
        let bytes = c
            .block(addr)
            .map_err(|e| fail(&rules::SNAP_SUPERBLOCK, format!("{what}: {e}")))?;
        let header = Header::read(&bytes)?;
        if header.kind() != OBJECT_TYPE_FS || header.storage() != Some(Storage::Physical) {
            return Err(fail(
                &rules::SNAP_SUPERBLOCK,
                format!(
                    "{what} is of type {:#x}, not a physical volume superblock",
                    header.type_and_flags
                ),
            ));
        }
        if !object::checksum_ok(&bytes) {
            return Err(fail(&rules::OBJECT_CHECKSUM, what));
        }
        let sb = Superblock::read(&bytes)?;
        if sb.magic != APFS_MAGIC {
            return Err(fail(&rules::SNAP_SUPERBLOCK, format!("{what}: apfs_magic")));
        }
        Ok(Volume {
            index: self.index,
            oid: addr,
            addr,
            sb,
            omap: self.omap.clone(),
            xid: snap.xid,
        })
    }
}
