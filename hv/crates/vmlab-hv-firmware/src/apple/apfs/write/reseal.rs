//! The system volume made again, sealed (card MC12d, #2787; stop S9).
//!
//! The kernel of macOS mounts its root only from a sealed volume with a
//! snapshot, whose root hash the boot chain hands it (B3; MC12d of
//! `MC6-REPORT.md`, measured by a boot). The system volume of the user's
//! restore image is not sealed and has no snapshot (MU18): Apple's
//! installer seals it. So the composer makes the volume again, with the
//! seal writer ([`super::volume::Seal`]):
//!
//! - **The file data stays where it is.** Every block of a file extent of
//!   the user's volume keeps its address and its bytes: the new volume's
//!   file extents name them, the container leaves them to the caller
//!   ([`super`]), and the composer copies them from the source.
//! - **The records are the user's**, as its file-system tree holds them,
//!   in the same order of keys: inodes, directory entries, attributes,
//!   stream identifiers, sibling links. The file extents move to the file
//!   extent tree (page 154). File data hashes of the source, where it is
//!   sealed already, are dropped and made again from the data.
//! - **The metadata is new**: the hashed tree, the file data hashes, the
//!   integrity metadata, the object map, the extent-reference tree, the
//!   superblock, and one snapshot of the volume as written.
//! - **The seal is the writer's own.** Its root hash is the hash of the
//!   tree this writer builds, and not the value of the restore image's
//!   root hash file: that one is the hash of the tree Apple's installer
//!   would build, whose shape no text gives. The boot stage hands the
//!   kernel the hash of the volume on the disk
//!   ([`super::disk::boot_volume`]), and the driver checks the volume
//!   against it as on a Mac.
//!
//! What it refuses, by name: a stream with a hole or a gap, a file extent
//! with flag bits or a crypto identifier, a ghost record, two streams that
//! share a block ([`super::volume::extent_refs`]): the writer makes none
//! of them and the user's image has none (MC12d, measured: counts).

use std::collections::BTreeMap;

use super::super::btree;
use super::super::check::{fail, rules};
use super::super::container::Container;
use super::super::object::Storage;
use super::super::volume::{
    self as rvolume, APFS_INCOMPAT_NORMALIZATION_INSENSITIVE, APFS_TYPE_FILE_EXTENT,
    APFS_TYPE_FILE_INFO, FILE_EXTENT_VAL_LEN, J_FILE_EXTENT_LEN_MASK, Volume,
};
use super::volume::{HASH_CHUNK_BLOCKS, Seal, VolumeSpec, file_info, jkey};

/// The start of the snapshot's name, the form the guide gives the
/// snapshot a Mac boots from (page 101); the composer adds the volume's
/// identifier in hex.
pub const SNAPSHOT_PREFIX: &str = "com.apple.os.update-";

/// A volume of the user's container as the composer makes it again.
#[derive(Clone, Debug)]
pub struct Remade {
    /// The volume to write: sealed, with one snapshot.
    pub volume: VolumeSpec,
    /// The blocks of its file data, which stay where the source has them:
    /// (first block, count), sorted, none touching the next.
    pub kept: Vec<(u64, u64)>,
    /// The name of its snapshot.
    pub snapshot: String,
}

/// The name of the snapshot of the volume `uuid`.
pub fn snapshot_name(uuid: [u8; 16]) -> String {
    let hex: String = uuid.iter().map(|b| format!("{b:02X}")).collect();
    format!("{SNAPSHOT_PREFIX}{hex}")
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    b.get(at..at + 8)
        .and_then(|s| s.try_into().ok())
        .map_or(0, u64::from_le_bytes)
}

/// The streams of `v` with their file extents, (logical address, bytes,
/// block) sorted by address, and its records without the file extents and
/// the file data hashes.
type Gathered = (Vec<Record>, BTreeMap<u64, Vec<(u64, u64, u64)>>);
/// A record of the file-system tree: its key and its value.
type Record = (Vec<u8>, Vec<u8>);

fn gather(c: &Container<'_>, v: &Volume) -> Result<Gathered, String> {
    let name = &v.sb.volname;
    let bs = u64::from(c.block_size);
    let mut records = Vec::new();
    let mut extents: BTreeMap<u64, Vec<(u64, u64, u64)>> = BTreeMap::new();
    let mut extent = |id: u64, logical: u64, len_and_flags: u64, phys: u64, crypto: u64| {
        let len = len_and_flags & J_FILE_EXTENT_LEN_MASK;
        if len_and_flags != len || crypto != 0 {
            return Err(fail(
                &rules::FILE_EXTENT,
                format!(
                    "volume {name}: an extent of stream {id} with flags or a crypto identifier, which the composer does not write"
                ),
            ));
        }
        if phys == 0 || len == 0 || !len.is_multiple_of(bs) || !logical.is_multiple_of(bs) {
            return Err(fail(
                &rules::FILE_EXTENT,
                format!(
                    "volume {name}: stream {id} has a hole or an extent that is not whole blocks, at {logical}"
                ),
            ));
        }
        extents.entry(id).or_default().push((logical, len, phys));
        Ok(())
    };
    let (addr, root) = v.fs_root(c)?;
    let load = v.fs_loader(c, &root);
    btree::walk(addr, root, &*load, &mut |visit| {
        if visit.node.level != 0 {
            return Ok(());
        }
        for e in visit.entries {
            let (id, kind) = rvolume::key_id(&e.key);
            let Some(value) = &e.value else {
                return Err(format!(
                    "volume {name}: a ghost record of object {id}, which the composer does not write"
                ));
            };
            match kind {
                APFS_TYPE_FILE_INFO => {}
                APFS_TYPE_FILE_EXTENT => {
                    if e.key.len() < 16 || value.len() < 16 {
                        return Err(fail(
                            &rules::FS_RECORD,
                            format!("volume {name}: a file extent record of object {id}"),
                        ));
                    }
                    extent(
                        id,
                        u64_at(&e.key, 8),
                        u64_at(value, 0),
                        u64_at(value, 8),
                        u64_at(value, 16),
                    )?;
                }
                _ => records.push((e.key.clone(), value.clone())),
            }
        }
        Ok(())
    })?;
    // A sealed source keeps its extents in the file extent tree.
    if v.sb.fext_tree_oid != 0 {
        let storage = Storage::of(v.sb.fext_tree_type).unwrap_or(Storage::Physical);
        let omap = (storage == Storage::Virtual).then_some(&v.omap);
        let (addr, root) = c.tree_root(v.sb.fext_tree_oid, storage, omap)?;
        let load = c.loader(storage, omap, Container::node_size(&root));
        btree::walk(addr, root, &*load, &mut |visit| {
            if visit.node.level != 0 {
                return Ok(());
            }
            for e in visit.entries {
                let value = e
                    .value
                    .as_ref()
                    .filter(|v| v.len() >= 16 && e.key.len() >= 16);
                let Some(value) = value else {
                    return Err(fail(
                        &rules::FEXT_TREE,
                        format!("volume {name}: a short record of the file extent tree"),
                    ));
                };
                extent(
                    u64_at(&e.key, 0),
                    u64_at(&e.key, 8),
                    u64_at(value, 0),
                    u64_at(value, 8),
                    0,
                )?;
            }
            Ok(())
        })?;
    }
    for (id, list) in &mut extents {
        list.sort();
        let mut at = 0;
        for (logical, len, _) in list.iter() {
            if *logical != at {
                return Err(fail(
                    &rules::FILE_EXTENTS,
                    format!("volume {name}: stream {id} has a gap or an overlap at {at}"),
                ));
            }
            at += len;
        }
    }
    Ok((records, extents))
}

/// The file data hashes of the streams of `extents` (O9): one for each
/// [`HASH_CHUNK_BLOCKS`] blocks of a stream's logical range, read from
/// `c` through its extents. The blocks are read in the order of their
/// addresses, a stream at a time by its first block, so that a source
/// that unpacks its data in pieces reads each piece once.
fn data_hashes(
    c: &Container<'_>,
    extents: &BTreeMap<u64, Vec<(u64, u64, u64)>>,
    seal: Seal,
) -> Result<Vec<Record>, String> {
    let bs = u64::from(c.block_size);
    let chunk = HASH_CHUNK_BLOCKS * bs;
    let mut order: Vec<(u64, u64)> = extents
        .iter()
        .filter_map(|(id, list)| list.first().map(|first| (first.2, *id)))
        .collect();
    order.sort();
    let mut out = Vec::new();
    let mut data = Vec::with_capacity(chunk as usize);
    for (_, id) in order {
        let list = &extents[&id];
        let end = list.last().map_or(0, |(logical, len, _)| logical + len);
        let mut at = 0;
        let mut index = 0;
        while at < end {
            let to = (at + chunk).min(end);
            data.clear();
            let mut pos = at;
            while pos < to {
                while list[index].0 + list[index].1 <= pos {
                    index += 1;
                }
                let (logical, len, phys) = list[index];
                let take = (logical + len).min(to) - pos;
                data.extend(c.bytes(phys + (pos - logical) / bs, take)?);
                pos += take;
            }
            out.push(file_info(id, at, (to - at) / bs, &seal.hash.digest(&data)));
            at = to;
        }
    }
    Ok(out)
}

/// The volume `v` of the container `c` made again, sealed and with one
/// snapshot: its records, its file extents naming the blocks the source
/// has them in, and the hashes of its file data.
pub fn remake(c: &Container<'_>, v: &Volume) -> Result<Remade, String> {
    let seal = Seal::sha256();
    let (mut records, extents) = gather(c, v)?;
    records.extend(data_hashes(c, &extents, seal)?);
    let mut kept: Vec<(u64, u64)> = Vec::new();
    let mut blocks: Vec<(u64, u64)> = Vec::new();
    for (id, list) in &extents {
        for (logical, len, phys) in list {
            let mut key = jkey(*id, APFS_TYPE_FILE_EXTENT);
            key.extend(logical.to_le_bytes());
            let mut value = vec![0u8; FILE_EXTENT_VAL_LEN];
            value[..8].copy_from_slice(&len.to_le_bytes());
            value[8..16].copy_from_slice(&phys.to_le_bytes());
            records.push((key, value));
            blocks.push((*phys, len / u64::from(c.block_size)));
        }
    }
    blocks.sort();
    for (first, count) in blocks {
        match kept.last_mut() {
            Some((s, n)) if *s + *n == first => *n += count,
            _ => kept.push((first, count)),
        }
    }
    let block = c.block(v.addr)?;
    let uuid: [u8; 16] = block
        .get(240..256)
        .and_then(|b| b.try_into().ok())
        .ok_or("the superblock of the volume is short")?;
    let snapshot = snapshot_name(uuid);
    let volume = VolumeSpec {
        case_insensitive: v.sb.case_insensitive(),
        normalization_insensitive: v.sb.incompatible_features
            & APFS_INCOMPAT_NORMALIZATION_INSENSITIVE
            != 0,
        group: (v.sb.volume_group_id != [0; 16]).then_some(v.sb.volume_group_id),
        records: Some(records),
        snapshot: Some(snapshot.clone()),
        seal: Some(seal),
        features: v.sb.features,
        ..VolumeSpec::new(&v.sb.volname, v.sb.role, uuid)
    };
    Ok(Remade {
        volume,
        kept,
        snapshot,
    })
}
