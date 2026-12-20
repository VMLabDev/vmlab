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
//! - **A compressed file stays compressed** (card MC12m): its inode, its
//!   `com.apple.decmpfs` attribute and its resource fork's stream are the
//!   user's, the stream at the blocks the source has it. The seal covers
//!   the fork's stream as the 13.5 kernel verifies it: the hashes of the
//!   decoded data, under the stream's identifier ([`seal_compressed`]).
//!   D2 of card MC12d wrote each compressed file as plain data; MC12m
//!   measured that a boot reaches the same stop without it, and D2 is
//!   gone.
//!
//! What it refuses, by name: a stream with a hole or a gap, a file extent
//! with flag bits or a crypto identifier, a ghost record, two streams that
//! share a block ([`super::volume::extent_refs`]): the writer makes none
//! of them and the user's image has none (MC12d, measured: counts).

use std::collections::{BTreeMap, BTreeSet};

use super::super::btree;
use super::super::check::{fail, rules};
use super::super::container::Container;
use super::super::object::Storage;
use super::super::volume::{
    self as rvolume, APFS_INCOMPAT_NORMALIZATION_INSENSITIVE, APFS_TYPE_FILE_EXTENT,
    APFS_TYPE_FILE_INFO, APFS_TYPE_INODE, APFS_TYPE_XATTR, FILE_EXTENT_VAL_LEN, INODE_VAL_LEN,
    J_FILE_EXTENT_LEN_MASK, S_IFMT, S_IFREG, Volume, XATTR_DATA_EMBEDDED, XATTR_DATA_STREAM,
};
use super::added::{self, Added, Placed};
use super::content::decompressed;
use super::volume::{HASH_CHUNK_BLOCKS, Seal, VolumeSpec, file_info, file_infos, jkey};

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
    /// The files of another container the volume gained
    /// ([`super::added`]): the stream and the blocks of each, past the
    /// blocks of every other file.
    pub added: Placed,
}

/// The names of the two attributes of a compressed file, each with its
/// null character (public: `sys/decmpfs.h` and `sys/xattr.h` of XNU).
pub const DECMPFS: &[u8] = b"com.apple.decmpfs\0";
pub const RESOURCE_FORK: &[u8] = b"com.apple.ResourceFork\0";
/// Where `mode` lies in `j_inode_val_t` (page 73).
const MODE_AT: usize = 80;
/// The largest compressed file the composer decodes: a limit of the
/// composer.
pub const MAX_PLAIN: u64 = 1 << 32;

/// The resource fork of a compressed file: in its record, or a stream of
/// the source by its size and its extents (logical address, bytes, block).
#[derive(Clone, Debug)]
pub enum Fork {
    Embedded(Vec<u8>),
    Stream(u64, Vec<(u64, u64, u64)>),
}

/// A compressed file of a source: what it is decoded from, and the blocks
/// its plain data goes to where the composer writes it so
/// ([`super::added`]).
#[derive(Clone, Debug)]
pub struct MadeFile {
    pub first: u64,
    pub blocks: u64,
    /// The value of its `com.apple.decmpfs` attribute.
    pub attr: Vec<u8>,
    pub fork: Option<Fork>,
}

impl MadeFile {
    /// The plain data, decoded from the source container `c`.
    pub fn decode(&self, c: &Container<'_>) -> Result<Vec<u8>, String> {
        let fork = match &self.fork {
            None => None,
            Some(Fork::Embedded(bytes)) => Some(bytes.clone()),
            Some(Fork::Stream(size, extents)) => Some(stream(c, *size, extents)?),
        };
        decompressed(&self.attr, fork.as_deref(), MAX_PLAIN)
    }
}

/// The `size` bytes of a stream of `c` with the extents `extents`.
fn stream(c: &Container<'_>, size: u64, extents: &[(u64, u64, u64)]) -> Result<Vec<u8>, String> {
    let bs = u64::from(c.block_size);
    let mut out = Vec::with_capacity(size as usize);
    // An extent longer than the reader reads in one piece is read in
    // pieces of whole blocks.
    let piece = (super::super::container::MAX_OBJECT / bs).max(1);
    for &(logical, len, phys) in extents {
        if logical >= size {
            break;
        }
        let blocks = len.min((size - logical).next_multiple_of(bs)) / bs;
        let mut done = 0;
        while done < blocks {
            let n = piece.min(blocks - done);
            out.extend(c.bytes(phys + done, n * bs)?);
            done += n;
        }
    }
    if (out.len() as u64) < size {
        return Err(format!(
            "a resource fork of {size} bytes with {} bytes of extents",
            out.len()
        ));
    }
    out.truncate(size as usize);
    Ok(out)
}

/// The value of an attribute record that holds its data: the data.
pub fn embedded(value: &[u8]) -> Option<&[u8]> {
    let flags = u16::from_le_bytes(value.get(0..2)?.try_into().ok()?);
    let len = usize::from(u16::from_le_bytes(value.get(2..4)?.try_into().ok()?));
    (flags & XATTR_DATA_EMBEDDED != 0)
        .then(|| value.get(4..4 + len))
        .flatten()
}

/// The compressed files of the gathered `records`: each regular file with
/// the attribute [`DECMPFS`], by its inode's place and its attributes'
/// places in `records`.
#[derive(Default)]
struct Packed {
    /// Inode identifier to the places of its inode record and its
    /// `com.apple.decmpfs` record.
    files: BTreeMap<u64, (usize, usize)>,
    /// Inode identifier to the place of its resource fork record.
    forks: BTreeMap<u64, usize>,
}

/// The compressed files of a volume by their decmpfs kind (card MC12m):
/// for each kind, the files, how many keep their data in a resource fork
/// stream, and the bytes of those streams. Kinds and counts only.
pub fn compressed_kinds(
    c: &Container<'_>,
    v: &Volume,
) -> Result<BTreeMap<u32, (u64, u64, u64)>, String> {
    // An inode's attributes are in the order of their names, and the
    // resource fork's comes before the decmpfs attribute: both are taken
    // by the inode and joined after the walk.
    let mut kind_of: BTreeMap<u64, u32> = BTreeMap::new();
    let mut fork_of: BTreeMap<u64, u64> = BTreeMap::new();
    let (addr, root) = v.fs_root(c)?;
    let load = v.fs_loader(c, &root);
    btree::walk(addr, root, &*load, &mut |visit| {
        if visit.node.level != 0 {
            return Ok(());
        }
        for e in visit.entries {
            let (id, kind) = rvolume::key_id(&e.key);
            let Some(value) = &e.value else { continue };
            if kind != APFS_TYPE_XATTR {
                continue;
            }
            match rvolume::xattr_name(&e.key) {
                Ok(n) if n == DECMPFS => {
                    let k = embedded(value)
                        .and_then(|a| a.get(4..8))
                        .map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()));
                    kind_of.insert(id, k);
                }
                Ok(n) if n == RESOURCE_FORK && value.len() >= 20 => {
                    let flags = u16::from_le_bytes([value[0], value[1]]);
                    if flags & XATTR_DATA_STREAM != 0 {
                        fork_of.insert(id, u64_at(value, 12));
                    }
                }
                _ => {}
            }
        }
        Ok(())
    })?;
    let mut kinds: BTreeMap<u32, (u64, u64, u64)> = BTreeMap::new();
    for (id, k) in kind_of {
        let entry = kinds.entry(k).or_default();
        entry.0 += 1;
        if let Some(bytes) = fork_of.get(&id) {
            entry.1 += 1;
            entry.2 += bytes;
        }
    }
    Ok(kinds)
}

/// The file data hashes of the compressed files of `packed` kept as the
/// source holds them (card MC12m): the hashes of each file whose data is
/// in a resource fork stream are of its decoded data, from logical
/// address zero of the decoded file, under the identifier of the fork's
/// stream. The 13.5 kernel verifies a compressed file's data after it
/// decodes it, at the decoded offset (`decmpfs_read_compressed` of open
/// XNU, `VNOP_VERIFY`), and the driver names the stream; a boot with the
/// hashes of the stored bytes ended in the driver's hash mismatch for the
/// first 16 KiB (run n1). Returns the hashes and the fork streams hashed.
fn seal_compressed(
    c: &Container<'_>,
    name: &str,
    records: &[Record],
    packed: &Packed,
    extents: &BTreeMap<u64, Vec<(u64, u64, u64)>>,
    seal: Seal,
) -> Result<(Vec<Record>, BTreeSet<u64>), String> {
    let mut hashes = Vec::new();
    let mut forks = BTreeSet::new();
    for (&id, &(inode_at, attr_at)) in &packed.files {
        let value = &records[inode_at].1;
        let mode = u16::from_le_bytes([value[MODE_AT], value[MODE_AT + 1]]);
        let Some(&fork_at) = packed.forks.get(&id) else {
            continue;
        };
        let v = &records[fork_at].1;
        if mode & S_IFMT != S_IFREG
            || v.len() < 20
            || u16::from_le_bytes([v[0], v[1]]) & XATTR_DATA_STREAM == 0
        {
            continue;
        }
        let refused = |why: String| format!("volume {name}: the compressed file {id}: {why}");
        let stream_id = u64_at(v, 4);
        let list = extents
            .get(&stream_id)
            .ok_or_else(|| refused("its resource fork stream has no file extent".into()))?;
        let attr = embedded(&records[attr_at].1)
            .ok_or_else(|| refused("its decmpfs attribute is not in its record".into()))?
            .to_vec();
        let file = MadeFile {
            first: 0,
            blocks: 0,
            attr,
            fork: Some(Fork::Stream(u64_at(v, 12), list.clone())),
        };
        let data = file.decode(c).map_err(refused)?;
        hashes.extend(file_infos(stream_id, &data, c.block_size, seal.hash));
        forks.insert(stream_id);
    }
    Ok((hashes, forks))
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
type Gathered = (Vec<Record>, BTreeMap<u64, Vec<(u64, u64, u64)>>, Packed);
/// A record of the file-system tree: its key and its value.
type Record = (Vec<u8>, Vec<u8>);

fn gather(c: &Container<'_>, v: &Volume) -> Result<Gathered, String> {
    let name = &v.sb.volname;
    let bs = u64::from(c.block_size);
    let mut records = Vec::new();
    let mut packed = Packed::default();
    // The inode record the walk saw last: its attributes follow it.
    let mut inode: Option<(u64, usize)> = None;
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
                _ => {
                    let at = records.len();
                    if kind == APFS_TYPE_INODE && value.len() >= INODE_VAL_LEN {
                        inode = Some((id, at));
                    } else if kind == APFS_TYPE_XATTR
                        && let Some((of, inode_at)) = inode
                        && of == id
                    {
                        match rvolume::xattr_name(&e.key) {
                            Ok(n) if n == DECMPFS => {
                                packed.files.insert(id, (inode_at, at));
                            }
                            Ok(n) if n == RESOURCE_FORK => {
                                packed.forks.insert(id, at);
                            }
                            _ => {}
                        }
                    }
                    records.push((e.key.clone(), value.clone()));
                }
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
    Ok((records, extents, packed))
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
/// has them in, and the hashes of its file data; its compressed files stay
/// as the source holds them (card MC12m). With `gains`, the volume gains
/// those files of another container, their data in blocks past every
/// other and below `limit`, the blocks of the container it is written
/// into (card MC12e, stop S13).
pub fn remake(
    c: &Container<'_>,
    v: &Volume,
    limit: u64,
    gains: Option<&Added<'_, '_>>,
) -> Result<Remade, String> {
    let seal = Seal::sha256();
    let (mut records, mut extents, packed) = gather(c, v)?;
    // The resource fork streams of compressed files, hashed from their
    // decoded data and kept where the source has them.
    let (hashes, sealed) = seal_compressed(c, &v.sb.volname, &records, &packed, &extents, seal)?;
    // The streams of the gained files, whose data is not the source's.
    let mut gained = BTreeSet::new();
    records.extend(hashes);
    let mut placed = Placed::new();
    if let Some(gains) = gains {
        let bs = u64::from(c.block_size);
        let next = extents
            .values()
            .flatten()
            .map(|(_, len, phys)| phys + len / bs)
            .max()
            .unwrap_or(0);
        let naming = super::files::Naming {
            case_insensitive: v.sb.case_insensitive(),
            hashed: v.sb.hashed_names(),
        };
        placed = added::add(
            &mut records,
            v.root_dir(c),
            naming,
            gains,
            c.block_size,
            next,
            limit,
        )
        .map_err(|e| format!("volume {}: {e}", v.sb.volname))?;
        // Hashed from the container the files come from: a plain file
        // by its extents there, a compressed one from its decoded data.
        records.extend(added::hashes(
            gains,
            &placed,
            &mut |from| data_hashes(gains.c, from, seal),
            &mut |id, data| file_infos(id, data, c.block_size, seal.hash),
        )?);
        gained.extend(placed.iter().map(|p| p.0));
        extents.extend(added::extents_of(&placed, c.block_size));
    }
    // The streams whose data the source holds: hashed from it, and kept.
    // A compressed file's resource fork stream is hashed by
    // [`seal_compressed`].
    let mut held = extents.clone();
    held.retain(|id, _| !gained.contains(id) && !sealed.contains(id));
    records.extend(data_hashes(c, &held, seal)?);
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
            if !gained.contains(id) {
                blocks.push((*phys, len / u64::from(c.block_size)));
            }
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
        added: placed,
    })
}
