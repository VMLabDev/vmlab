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
//! - **A compressed file becomes plain data** (stop S11). A sealed volume
//!   of Apple holds no compressed file and no attribute in a stream
//!   (measured on the restore image's sealed volume), and the 13.5 driver
//!   does not read the resource fork of one on a sealed volume: the exec
//!   of the first process failed there. So a regular file with the
//!   attribute `com.apple.decmpfs` is decoded
//!   ([`super::content::decompressed`]); its inode gets a data stream,
//!   loses the compressed flag and the uncompressed size, and says that it
//!   has no resource fork; the two attributes and the resource fork's
//!   stream are dropped. The plain data goes to blocks past the last file
//!   extent of the source, which the composed container leaves to it, and
//!   it is made again when the disk is written ([`Decoded`]): the composer
//!   holds none of it. A program reads the same bytes as before.
//!
//! What it refuses, by name: a stream with a hole or a gap, a file extent
//! with flag bits or a crypto identifier, a ghost record, two streams that
//! share a block ([`super::volume::extent_refs`]): the writer makes none
//! of them and the user's image has none (MC12d, measured: counts).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use super::super::Source;
use super::super::btree;
use super::super::check::{fail, rules};
use super::super::container::Container;
use super::super::object::Storage;
use super::super::volume::{
    self as rvolume, APFS_INCOMPAT_NORMALIZATION_INSENSITIVE, APFS_TYPE_DSTREAM_ID,
    APFS_TYPE_FILE_EXTENT, APFS_TYPE_FILE_INFO, APFS_TYPE_INODE, APFS_TYPE_XATTR,
    FILE_EXTENT_VAL_LEN, INO_EXT_TYPE_DSTREAM, INODE_VAL_LEN, J_FILE_EXTENT_LEN_MASK, S_IFMT,
    S_IFREG, Volume, XATTR_DATA_EMBEDDED, XATTR_DATA_STREAM,
};
use super::added::{self, Added, Placed};
use super::content::decompressed;
use super::files::{XF_SYSTEM_FIELD, dstream, xf_blob};
use super::inplace::Made;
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
    /// The compressed files written as plain data, by their first block.
    pub made: Vec<MadeFile>,
    /// The files of another container the volume gained
    /// ([`super::added`]): the stream and the blocks of each, past the
    /// blocks of `made`.
    pub added: Placed,
}

/// The names of the two attributes of a compressed file, each with its
/// null character (public: `sys/decmpfs.h` and `sys/xattr.h` of XNU).
pub const DECMPFS: &[u8] = b"com.apple.decmpfs\0";
pub const RESOURCE_FORK: &[u8] = b"com.apple.ResourceFork\0";
/// `UF_COMPRESSED` of `sys/stat.h`, and where `bsd_flags`, `mode`,
/// `internal_flags` and `uncompressed_size` lie in `j_inode_val_t` (pages
/// 73 to 76).
const UF_COMPRESSED: u32 = 0x20;
const BSD_FLAGS_AT: usize = 68;
const MODE_AT: usize = 80;
const INTERNAL_FLAGS_AT: usize = 48;
const UNCOMPRESSED_SIZE_AT: usize = 84;
/// INODE_HAS_RSRC_FORK, INODE_NO_RSRC_FORK, INODE_HAS_UNCOMPRESSED_SIZE
/// (page 78).
const INODE_HAS_RSRC_FORK: u64 = 0x4000;
const INODE_NO_RSRC_FORK: u64 = 0x8000;
const INODE_HAS_UNCOMPRESSED_SIZE: u64 = 0x40000;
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

/// A compressed file of the source written as plain data: the blocks the
/// data goes to, and what it is decoded from.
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

/// The plain data of the compressed files of a volume made again, decoded
/// from the source when the composed disk is read or written
/// ([`Made`]). It keeps the piece it decoded last, so a reader that goes
/// through the disk in order decodes each file once.
pub struct Decoded<'s> {
    c: Container<'s>,
    files: Vec<MadeFile>,
    ranges: Vec<(u64, u64)>,
    last: RefCell<Option<(usize, Rc<Vec<u8>>)>>,
}

impl<'s> Decoded<'s> {
    pub fn new(source: &'s dyn Source, files: Vec<MadeFile>) -> Result<Decoded<'s>, String> {
        let ranges = files.iter().map(|f| (f.first, f.blocks)).collect();
        Ok(Decoded {
            c: Container::open(source)?,
            files,
            ranges,
            last: RefCell::new(None),
        })
    }
}

impl Made for Decoded<'_> {
    fn ranges(&self) -> &[(u64, u64)] {
        &self.ranges
    }

    fn bytes(&self, index: usize) -> Result<Rc<Vec<u8>>, String> {
        if let Some((at, data)) = &*self.last.borrow()
            && *at == index
        {
            return Ok(data.clone());
        }
        let file = self
            .files
            .get(index)
            .ok_or_else(|| format!("no made piece {index}"))?;
        let data = Rc::new(file.decode(&self.c)?);
        *self.last.borrow_mut() = Some((index, data.clone()));
        Ok(data)
    }
}

/// The value of an attribute record that holds its data: the data.
pub fn embedded(value: &[u8]) -> Option<&[u8]> {
    let flags = u16::from_le_bytes(value.get(0..2)?.try_into().ok()?);
    let len = usize::from(u16::from_le_bytes(value.get(2..4)?.try_into().ok()?));
    (flags & XATTR_DATA_EMBEDDED != 0)
        .then(|| value.get(4..4 + len))
        .flatten()
}

/// The inode value `value` of a compressed file as the inode of a plain
/// file of `size` bytes.
fn plain_inode(value: &[u8], size: u64, bs: u32) -> Result<Vec<u8>, String> {
    let mut v = value[..INODE_VAL_LEN].to_vec();
    let bsd = u32::from_le_bytes(v[BSD_FLAGS_AT..BSD_FLAGS_AT + 4].try_into().unwrap());
    v[BSD_FLAGS_AT..BSD_FLAGS_AT + 4].copy_from_slice(&(bsd & !UF_COMPRESSED).to_le_bytes());
    let flags = u64_at(&v, INTERNAL_FLAGS_AT);
    let flags = (flags & !(INODE_HAS_RSRC_FORK | INODE_HAS_UNCOMPRESSED_SIZE)) | INODE_NO_RSRC_FORK;
    v[INTERNAL_FLAGS_AT..INTERNAL_FLAGS_AT + 8].copy_from_slice(&flags.to_le_bytes());
    v[UNCOMPRESSED_SIZE_AT..UNCOMPRESSED_SIZE_AT + 8].fill(0);
    let mut fields = rvolume::xfields(&value[INODE_VAL_LEN..])?.fields;
    if fields.iter().any(|(t, _, _)| *t == INO_EXT_TYPE_DSTREAM) {
        return Err("a compressed file whose inode has a data stream".into());
    }
    if size > 0 {
        // After the fields of a lower type, as the writer orders them.
        let at = fields
            .iter()
            .position(|(t, _, _)| *t > INO_EXT_TYPE_DSTREAM)
            .unwrap_or(fields.len());
        fields.insert(
            at,
            (INO_EXT_TYPE_DSTREAM, XF_SYSTEM_FIELD, dstream(size, bs)),
        );
    }
    if !fields.is_empty() {
        v.extend(xf_blob(&fields));
    }
    Ok(v)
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

/// What [`unpack`] gives: the made files, their file data hashes, and the
/// streams that are made.
type Unpacked = (Vec<MadeFile>, Vec<Record>, BTreeSet<u64>);

/// Write the compressed files of `packed` as plain data (S11): change
/// their records in `records`, take the resource forks out of `extents`
/// and put the new data streams in, from block `next` on and below
/// `limit`. Returns the made files, their file data hashes and the
/// streams that are made.
fn unpack(
    c: &Container<'_>,
    name: &str,
    records: &mut Vec<Record>,
    extents: &mut BTreeMap<u64, Vec<(u64, u64, u64)>>,
    packed: &Packed,
    seal: Seal,
    limit: u64,
) -> Result<Unpacked, String> {
    let bs = u64::from(c.block_size);
    let mut next = extents
        .values()
        .flatten()
        .map(|(_, len, phys)| phys + len / bs)
        .max()
        .unwrap_or(0);
    let mut made = Vec::new();
    let mut hashes = Vec::new();
    let mut streams = BTreeSet::new();
    let mut dropped = BTreeSet::new();
    for (&id, &(inode_at, attr_at)) in &packed.files {
        let value = &records[inode_at].1;
        let mode = u16::from_le_bytes([value[MODE_AT], value[MODE_AT + 1]]);
        if mode & S_IFMT != S_IFREG {
            continue;
        }
        let refused = |why: String| format!("volume {name}: the compressed file {id}: {why}");
        let attr = embedded(&records[attr_at].1)
            .ok_or_else(|| refused("its decmpfs attribute is not in its record".into()))?
            .to_vec();
        let fork_at = packed.forks.get(&id).copied();
        let fork = match fork_at {
            None => None,
            Some(at) => {
                let v = &records[at].1;
                let flags = u16::from_le_bytes([v[0], v[1]]);
                if flags & XATTR_DATA_STREAM != 0 && v.len() >= 20 {
                    let stream_id = u64_at(v, 4);
                    let list = extents.remove(&stream_id).unwrap_or_default();
                    dropped.insert(stream_id);
                    Some(Fork::Stream(u64_at(v, 12), list))
                } else {
                    let data = embedded(v)
                        .ok_or_else(|| refused("a resource fork record of no form".into()))?;
                    Some(Fork::Embedded(data.to_vec()))
                }
            }
        };
        let private = u64_at(value, 8);
        if extents.contains_key(&private) {
            return Err(refused("it has file extents of its own".into()));
        }
        let mut file = MadeFile {
            first: 0,
            blocks: 0,
            attr,
            fork,
        };
        let data = file.decode(c).map_err(refused)?;
        records[inode_at].1 =
            plain_inode(&records[inode_at].1, data.len() as u64, c.block_size).map_err(refused)?;
        records[attr_at].0.clear();
        if let Some(at) = fork_at {
            records[at].0.clear();
        }
        if data.is_empty() {
            continue;
        }
        file.blocks = (data.len() as u64).div_ceil(bs);
        file.first = next;
        next += file.blocks;
        if next > limit {
            return Err(format!(
                "volume {name}: the plain data of its compressed files needs blocks up to {next}, and the container has {limit}"
            ));
        }
        extents.insert(private, vec![(0, file.blocks * bs, file.first)]);
        streams.insert(private);
        records.push((
            jkey(private, APFS_TYPE_DSTREAM_ID),
            1u32.to_le_bytes().to_vec(),
        ));
        hashes.extend(file_infos(private, &data, c.block_size, seal.hash));
        made.push(file);
    }
    records.retain(|(k, _)| {
        let (id, kind) = rvolume::key_id(k);
        !k.is_empty() && !(kind == APFS_TYPE_DSTREAM_ID && dropped.contains(&id))
    });
    Ok((made, hashes, streams))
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
/// has them in, the hashes of its file data, and its compressed files as
/// plain data in blocks below `limit`, the blocks of the container it is
/// written into. With `gains`, the volume gains those files of another
/// container, their data in blocks past every other (card MC12e, stop
/// S13). With `plain` false the compressed files stay as the source holds
/// them (card MC12m).
pub fn remake(
    c: &Container<'_>,
    v: &Volume,
    limit: u64,
    gains: Option<&Added<'_, '_>>,
    plain: bool,
) -> Result<Remade, String> {
    let seal = Seal::sha256();
    let (mut records, mut extents, packed) = gather(c, v)?;
    let (made, hashes, mut made_streams) = if plain {
        unpack(
            c,
            &v.sb.volname,
            &mut records,
            &mut extents,
            &packed,
            seal,
            limit,
        )?
    } else {
        (Vec::new(), Vec::new(), BTreeSet::new())
    };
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
        made_streams.extend(placed.iter().map(|p| p.0));
        extents.extend(added::extents_of(&placed, c.block_size));
    }
    // The streams whose data the source holds: hashed from it, and kept.
    let mut held = extents.clone();
    held.retain(|id, _| !made_streams.contains(id));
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
            if !made_streams.contains(id) {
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
        made,
        added: placed,
    })
}
