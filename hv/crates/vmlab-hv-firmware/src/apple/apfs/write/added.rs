//! Files of another container on the system volume made again (card
//! MC12e, #2793; stop S13).
//!
//! On macOS 13 the dyld shared cache, with the system library every
//! program loads, is not on the system volume: it is in a second image of
//! the restore image, the OS cryptex. A Mac grafts that image into the
//! Preboot volume when the first process starts: the dynamic loader of
//! that process asks for it (`ignite` in `CacheFinder` of the published
//! dyld, `dyld/DyldProcessConfig.cpp`), and the kernel's side is the
//! `graftdmg` call with a manifest (published XNU, `bsd/vfs/vfs_syscalls.c`).
//! That manifest is signed by Apple for one machine (B4), and the model
//! has none.
//!
//! The published dyld has a second place: when the graft gives no cache
//! and does not halt, it opens the system cache directory,
//! `/System/Library/dyld/` (`getSystemCacheDir`,
//! `MACOSX_MRM_DYLD_SHARED_CACHE_DIR` of `dyld_cache_format.h`), and the
//! published kernel lists the same directory first among the places of a
//! shared cache (`scdir_path` of `bsd/vm/vm_unix.c`). So the composer puts
//! the files of that directory of the user's cryptex image into that
//! directory of the system volume it makes again and seals (the design D3
//! of MC12e in `MC6-REPORT.md`). An image with the ticket of the board
//! needs none of this: the guest attaches the cryptex itself (FB17, card
//! #3100).
//!
//! - **The files** are every regular file of [`CACHE_DIR`] of the one
//!   volume of the cryptex's container, and of [`DRIVERKIT_CACHE_DIR`],
//!   the shared cache of the driver extensions, where the cryptex has it
//!   (card #2852, stop S31), each into the same directory of the system
//!   volume, with the owner, the group, the
//!   permission bits and the BSD flags it has there. The cryptex holds
//!   them compressed (measured on the user's image: the attribute
//!   `com.apple.decmpfs` of kind 14 and the data in the resource fork,
//!   LZBITMAP, [`super::super::super::lzbitmap`]), and the
//!   composer writes each as plain data (D3 of MC12e; the system
//!   volume's own compressed files stay compressed, [`super::reseal`],
//!   card MC12m); a file that is plain data there is copied. A file of no
//!   data, and a file compressed in a kind the composer does not read,
//!   is left out and named to the caller with the reason. A file with a
//!   hole is refused by name.
//! - **The records** are new: an inode, a directory entry, a data stream
//!   and its file extent for each, and the directories of the path that
//!   the volume lacks. The directory they go into counts them.
//! - **The data** goes to blocks past the last block the volume uses, a
//!   run for each file. It is read from the cryptex, and decoded, when the
//!   disk is read or written ([`AddedData`]) and held nowhere.
//! - **The seal** covers them as it covers every file: the file data
//!   hashes are made from the data ([`super::reseal`]).
//!
//! No check of the guest is turned off: the loader finds the cache where
//! its published source looks, and the kernel judges the file as it
//! judges any shared cache file.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use super::super::container::Container;
use super::super::unicode;
use super::super::volume::{
    self as rvolume, APFS_TYPE_DIR_REC, APFS_TYPE_DSTREAM_ID, APFS_TYPE_INODE, APFS_TYPE_XATTR,
    DREC_VAL_LEN, INO_EXT_TYPE_DSTREAM, INO_EXT_TYPE_NAME, INODE_VAL_LEN, S_IFDIR, S_IFMT, S_IFREG,
    Volume, XATTR_DATA_STREAM,
};
use super::content::DECMPFS_KINDS;
use super::files::{Naming, XF_DO_NOT_COPY, XF_SYSTEM_FIELD, drec_key, dstream, xf_blob};
use super::inplace::Made;
use super::reseal::{DECMPFS, Fork, MAX_PLAIN, MadeFile, RESOURCE_FORK, embedded};
use super::volume::jkey;

/// The directory of the dyld shared cache, in the cryptex's volume and on
/// the system volume alike (`MACOSX_MRM_DYLD_SHARED_CACHE_DIR` of the
/// published dyld, without its slashes).
pub const CACHE_DIR: &str = "System/Library/dyld";

/// The directory of the shared cache of DriverKit, the libraries every
/// driver extension loads, in the cryptex's volume and on the system
/// volume alike (`DRIVERKIT_DYLD_SHARED_CACHE_DIR` of the published dyld,
/// without its slashes). The system volume of macOS 13 has no such
/// directory, and the DriverKit framework is on it without its library:
/// the loader of a driver extension that finds no cache there ends the
/// process because a library is missing, the extension's server never
/// checks in, and the registry stays busy until the watchdog panics (card
/// #2852, stop S31: a trace of the two extensions' system calls, and the
/// directory listed in the user's cryptex image).
pub const DRIVERKIT_CACHE_DIR: &str = "System/DriverKit/System/Library/dyld";

/// The directories of the cryptex whose files the system volume gains, in
/// this order. The first is required, the second is taken where the
/// cryptex has it.
pub const CACHE_DIRS: [&str; 2] = [CACHE_DIR, DRIVERKIT_CACHE_DIR];

/// The most bytes of added data the composer reads in one piece.
pub const PIECE: u64 = 16 << 20;

/// `UF_COMPRESSED` of `sys/stat.h`.
const UF_COMPRESSED: u32 = 0x20;
/// INODE_NO_RSRC_FORK (page 78 of the reference).
const INODE_NO_RSRC_FORK: u64 = 0x8000;
/// Where `nchildren`, `bsd_flags`, `owner`, `group` and `mode` lie in
/// `j_inode_val_t` (pages 73 to 76).
const NCHILDREN_AT: usize = 56;
const BSD_FLAGS_AT: usize = 68;
const OWNER_AT: usize = 72;
const GROUP_AT: usize = 76;
const MODE_AT: usize = 80;

/// Where the data of an added file is in the other container.
#[derive(Clone, Debug)]
pub enum Data {
    /// Plain data: its file extents, (logical address, bytes, block),
    /// whole blocks from zero with no gap.
    Plain(Vec<(u64, u64, u64)>),
    /// A compressed file: its `com.apple.decmpfs` attribute and its
    /// resource fork ([`MadeFile::decode`]).
    Packed(MadeFile),
}

/// A file of another container that the volume made again gains.
#[derive(Clone, Debug)]
pub struct AddedFile {
    /// The directory it goes into, its parts separated by `/`, from the
    /// root: the same as the one it is in there.
    pub dir: String,
    pub name: String,
    /// Its size in bytes, as plain data.
    pub size: u64,
    pub data: Data,
    /// The permission bits, the owner, the group and the BSD flags of its
    /// inode there, without the compressed flag.
    pub mode: u16,
    pub owner: u32,
    pub group: u32,
    pub bsd_flags: u32,
}

impl AddedFile {
    /// How the reports name it: its name in [`CACHE_DIR`], its path from
    /// the root in another directory.
    pub fn shown(&self) -> String {
        shown(&self.dir, &self.name)
    }

    /// The plain data of a compressed file, decoded from `c`.
    fn decoded(&self, file: &MadeFile, c: &Container<'_>) -> Result<Vec<u8>, String> {
        let data = file.decode(c).map_err(|e| format!("{}: {e}", self.name))?;
        if data.len() as u64 != self.size {
            return Err(format!(
                "{}: {} bytes decoded, and its header names {}",
                self.name,
                data.len(),
                self.size
            ));
        }
        Ok(data)
    }
}

/// How the reports name the file `name` of the directory `dir`.
fn shown(dir: &str, name: &str) -> String {
    if dir == CACHE_DIR {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

/// The files the volume made again gains and the container their data is
/// read from. The files of one directory are next to each other.
pub struct Added<'a, 's> {
    pub c: &'a Container<'s>,
    pub files: Vec<AddedFile>,
    /// Every timestamp of the new records, in nanoseconds since 1970.
    pub time: u64,
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4)
        .and_then(|s| s.try_into().ok())
        .map_or(0, u32::from_le_bytes)
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    b.get(at..at + 8)
        .and_then(|s| s.try_into().ok())
        .map_or(0, u64::from_le_bytes)
}

/// The regular files of the directory `dir` of the volume `v` of `c`, in
/// the order of their names, and those it leaves out, each by its name
/// and the reason: a file of no data, and a file compressed in a kind the
/// composer does not read ([`DECMPFS_KINDS`]). A container without the
/// directory is refused by the directory's name, and a file with a hole by
/// its own.
pub fn files_of(
    c: &Container<'_>,
    v: &Volume,
    dir: &str,
) -> Result<(Vec<AddedFile>, Vec<String>), String> {
    let bs = u64::from(c.block_size);
    let at = v
        .lookup(c, dir)
        .map_err(|e| format!("volume {}: no directory {dir} ({e})", v.sb.volname))?;
    let mut out = Vec::new();
    let mut left_out = Vec::new();
    for (name, id) in v.entries(c, at)? {
        let refused = |why: String| format!("volume {}: {dir}/{name}: {why}", v.sb.volname);
        let inode = v.inode(c, id).map_err(refused)?;
        if inode.mode & S_IFMT != S_IFREG {
            continue;
        }
        let records = v.records_of(c, id, APFS_TYPE_INODE)?;
        let value = records
            .first()
            .and_then(|r| r.value.as_ref())
            .filter(|value| value.len() >= INODE_VAL_LEN)
            .ok_or_else(|| refused("no inode record".into()))?;
        let bsd_flags = u32_at(value, BSD_FLAGS_AT);
        let (size, data) = match inode.dstream.filter(|(size, _)| *size > 0) {
            Some((size, _)) => {
                let extents = v.extents(c, inode.private_id).map_err(refused)?;
                let mut end = 0;
                for &(logical, len, phys) in &extents {
                    if logical != end || len == 0 || !len.is_multiple_of(bs) || phys == 0 {
                        return Err(refused(format!(
                            "a hole, a gap or an extent that is not whole blocks at {end}"
                        )));
                    }
                    end += len;
                }
                if end != size.next_multiple_of(bs) {
                    return Err(refused(format!("{size} bytes with {end} bytes of extents")));
                }
                (size, Data::Plain(extents))
            }
            None => match packed(c, v, id).map_err(refused)? {
                Some((size, file)) if size > 0 => {
                    let kind = u32_at(&file.attr, 4);
                    if !DECMPFS_KINDS.contains(&kind) {
                        left_out.push(format!("{} (decmpfs kind {kind})", shown(dir, &name)));
                        continue;
                    }
                    (size, Data::Packed(file))
                }
                _ => {
                    left_out.push(format!("{} (no data)", shown(dir, &name)));
                    continue;
                }
            },
        };
        out.push(AddedFile {
            dir: dir.to_string(),
            name,
            size,
            data,
            mode: inode.mode & !S_IFMT,
            owner: u32_at(value, OWNER_AT),
            group: u32_at(value, GROUP_AT),
            bsd_flags: bsd_flags & !UF_COMPRESSED,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    left_out.sort();
    Ok((out, left_out))
}

/// The compressed file at inode `id` of `v`: the size its
/// `com.apple.decmpfs` header names and what it is decoded from; `None`
/// for a file without that attribute.
fn packed(c: &Container<'_>, v: &Volume, id: u64) -> Result<Option<(u64, MadeFile)>, String> {
    let mut attr = None;
    let mut fork = None;
    for r in v.records_of(c, id, APFS_TYPE_XATTR)? {
        let Some(value) = &r.value else { continue };
        match rvolume::xattr_name(&r.key)? {
            n if n == DECMPFS => {
                attr = Some(
                    embedded(value)
                        .ok_or("its decmpfs attribute is not in its record")?
                        .to_vec(),
                );
            }
            n if n == RESOURCE_FORK => {
                let flags = u16::from_le_bytes([value[0], value[1]]);
                fork = Some(if flags & XATTR_DATA_STREAM != 0 && value.len() >= 20 {
                    let stream = u64_at(value, 4);
                    Fork::Stream(u64_at(value, 12), v.extents(c, stream)?)
                } else {
                    Fork::Embedded(
                        embedded(value)
                            .ok_or("a resource fork record of no form")?
                            .to_vec(),
                    )
                });
            }
            _ => {}
        }
    }
    let Some(attr) = attr else {
        return Ok(None);
    };
    if attr.len() < 16 {
        return Err(format!("a decmpfs attribute of {} bytes", attr.len()));
    }
    let size = u64_at(&attr, 8);
    if size > MAX_PLAIN {
        return Err(format!(
            "a compressed file of {size} bytes, more than the {MAX_PLAIN} the composer decodes"
        ));
    }
    Ok(Some((
        size,
        MadeFile {
            first: 0,
            blocks: 0,
            attr,
            fork,
        },
    )))
}

/// A record of the file-system tree: its key and its value.
type Record = (Vec<u8>, Vec<u8>);

/// The inode of `name` in the directory `dir` among `records`, as the
/// volume takes names.
fn child(records: &[Record], dir: u64, name: &str, naming: Naming) -> Result<Option<u64>, String> {
    let mut want = name.as_bytes().to_vec();
    want.push(0);
    let normal = naming
        .hashed
        .then(|| unicode::normalize(name, naming.case_insensitive));
    for (k, v) in records {
        if rvolume::key_id(k) != (dir, APFS_TYPE_DIR_REC) {
            continue;
        }
        let found = rvolume::drec_name(k, naming.hashed)?.name;
        let same = found == want
            || normal.as_ref().is_some_and(|n| {
                found
                    .strip_suffix(&[0])
                    .and_then(|f| std::str::from_utf8(f).ok())
                    .is_some_and(|f| unicode::normalize(f, naming.case_insensitive) == *n)
            });
        if same {
            if v.len() < DREC_VAL_LEN {
                return Err(format!("the entry {name} of directory {dir} has no value"));
            }
            return Ok(Some(u64_at(v, 0)));
        }
    }
    Ok(None)
}

/// An inode value: `parent`, `id`, the times, the flags, the count of
/// children or links, the owner, the group, the BSD flags and the mode,
/// then the extended fields.
#[allow(clippy::too_many_arguments)]
fn inode(
    parent: u64,
    id: u64,
    time: u64,
    flags: u64,
    count: u32,
    who: (u32, u32, u32),
    mode: u16,
    fields: &[(u8, u8, Vec<u8>)],
) -> Vec<u8> {
    let mut v = vec![0u8; INODE_VAL_LEN];
    v[0..8].copy_from_slice(&parent.to_le_bytes());
    v[8..16].copy_from_slice(&id.to_le_bytes());
    for at in [16, 24, 32, 40] {
        v[at..at + 8].copy_from_slice(&time.to_le_bytes());
    }
    v[48..56].copy_from_slice(&flags.to_le_bytes());
    v[NCHILDREN_AT..NCHILDREN_AT + 4].copy_from_slice(&count.to_le_bytes());
    v[BSD_FLAGS_AT..BSD_FLAGS_AT + 4].copy_from_slice(&who.2.to_le_bytes());
    v[OWNER_AT..OWNER_AT + 4].copy_from_slice(&who.0.to_le_bytes());
    v[GROUP_AT..GROUP_AT + 4].copy_from_slice(&who.1.to_le_bytes());
    v[MODE_AT..MODE_AT + 2].copy_from_slice(&mode.to_le_bytes());
    v.extend(xf_blob(fields));
    v
}

fn name_field(name: &str) -> (u8, u8, Vec<u8>) {
    let mut n = name.as_bytes().to_vec();
    n.push(0);
    (INO_EXT_TYPE_NAME, XF_DO_NOT_COPY, n)
}

/// A directory entry of `dir` for the inode `id` of the type `mode`.
fn entry(dir: u64, name: &str, id: u64, mode: u16, time: u64, naming: Naming) -> Record {
    let mut d = vec![0u8; DREC_VAL_LEN];
    d[0..8].copy_from_slice(&id.to_le_bytes());
    d[8..16].copy_from_slice(&time.to_le_bytes());
    d[16..18].copy_from_slice(&(mode >> 12).to_le_bytes());
    (drec_key(dir, name, naming), d)
}

/// What [`add`] placed: each file's new stream and the blocks of its data,
/// (stream, first block, blocks), in the order of `Added::files`.
pub type Placed = Vec<(u64, u64, u64)>;

/// Put the files of `added` into `records`, the records of a volume whose
/// root directory is `root` and which names files as `naming`: for each
/// directory of the files, the directories of its path that are missing,
/// then an inode, a directory entry and a data stream for each file, its data in blocks of `bs` bytes
/// from block `next` on and below `limit`. The records get no file extent
/// and no file data hash: the caller makes them from what is returned.
pub fn add(
    records: &mut Vec<Record>,
    root: u64,
    naming: Naming,
    added: &Added<'_, '_>,
    bs: u32,
    mut next: u64,
    limit: u64,
) -> Result<Placed, String> {
    if u64::from(added.c.block_size) != u64::from(bs) {
        return Err(format!(
            "the added files come from a container of {}-byte blocks, and the volume has {bs}",
            added.c.block_size
        ));
    }
    let mut next_id = records
        .iter()
        .map(|(k, _)| rvolume::key_id(k).0 + 1)
        .max()
        .unwrap_or(0)
        .max(rvolume::MIN_USER_INO_NUM);
    let time = added.time;
    // The place of each inode record the walk changes.
    let place = |records: &[Record], id: u64| {
        records
            .iter()
            .position(|(k, v)| {
                rvolume::key_id(k) == (id, APFS_TYPE_INODE) && v.len() >= INODE_VAL_LEN
            })
            .ok_or_else(|| format!("no inode record of {id}"))
    };
    let counted = |records: &mut [Record], at: usize, more: u32| {
        let v = &mut records[at].1;
        let n = u32_at(v, NCHILDREN_AT) + more;
        v[NCHILDREN_AT..NCHILDREN_AT + 4].copy_from_slice(&n.to_le_bytes());
    };
    let mut placed = Vec::new();
    for group in added.files.chunk_by(|a, b| a.dir == b.dir) {
        let mut dir = root;
        let mut dir_at = place(records, dir)?;
        let mut path = String::new();
        for part in group[0].dir.split('/').filter(|p| !p.is_empty()) {
            if !path.is_empty() {
                path.push('/');
            }
            path.push_str(part);
            let value = &records[dir_at].1;
            if rvolume::Inode::read(dir, value)?.dir_stats.is_some() {
                return Err(format!(
                    "the directory above {path} keeps directory stats, which the composer does not change"
                ));
            }
            match child(records, dir, part, naming)? {
                Some(id) => {
                    let at = place(records, id)?;
                    let mode =
                        u16::from_le_bytes([records[at].1[MODE_AT], records[at].1[MODE_AT + 1]]);
                    if mode & S_IFMT != S_IFDIR {
                        return Err(format!(
                            "{path} of the volume is not a directory (mode {mode:#o})"
                        ));
                    }
                    (dir, dir_at) = (id, at);
                }
                None => {
                    let id = next_id;
                    next_id += 1;
                    let who = (
                        u32_at(&records[dir_at].1, OWNER_AT),
                        u32_at(&records[dir_at].1, GROUP_AT),
                        0,
                    );
                    records.push(entry(dir, part, id, S_IFDIR, time, naming));
                    counted(records, dir_at, 1);
                    records.push((
                        jkey(id, APFS_TYPE_INODE),
                        inode(
                            dir,
                            id,
                            time,
                            0,
                            0,
                            who,
                            S_IFDIR | 0o755,
                            &[name_field(part)],
                        ),
                    ));
                    (dir, dir_at) = (id, records.len() - 1);
                }
            }
        }
        if rvolume::Inode::read(dir, &records[dir_at].1)?
            .dir_stats
            .is_some()
        {
            return Err(format!(
                "the directory {path} keeps directory stats, which the composer does not change"
            ));
        }
        for f in group {
            if child(records, dir, &f.name, naming)?.is_some() {
                return Err(format!(
                    "{path}/{} is on the volume already, and the composer replaces no file",
                    f.name
                ));
            }
            if f.size == 0 {
                return Err(format!("{path}/{}: an added file of no data", f.name));
            }
            let id = next_id;
            next_id += 1;
            let blocks = f.size.div_ceil(u64::from(bs));
            let first = next;
            next += blocks;
            if next > limit {
                return Err(format!(
                    "{path}/{} needs blocks up to {next}, and the container has {limit}",
                    f.name
                ));
            }
            records.push(entry(dir, &f.name, id, S_IFREG, time, naming));
            records.push((
                jkey(id, APFS_TYPE_INODE),
                inode(
                    dir,
                    id,
                    time,
                    INODE_NO_RSRC_FORK,
                    1,
                    (f.owner, f.group, f.bsd_flags),
                    S_IFREG | (f.mode & !S_IFMT),
                    &[
                        name_field(&f.name),
                        (INO_EXT_TYPE_DSTREAM, XF_SYSTEM_FIELD, dstream(f.size, bs)),
                    ],
                ),
            ));
            records.push((jkey(id, APFS_TYPE_DSTREAM_ID), 1u32.to_le_bytes().to_vec()));
            placed.push((id, first, blocks));
        }
        counted(records, dir_at, group.len() as u32);
    }
    Ok(placed)
}

/// One piece of the added data: the blocks of the other container it is
/// read from, (block, count) runs, or the compressed file it is decoded
/// from, by its place among the files.
#[derive(Clone, Debug)]
enum Piece {
    Blocks(Vec<(u64, u64)>),
    Decoded(usize),
}

/// The data of the added files, read from their container when the
/// composed disk is read or written ([`Made`]): a plain file in pieces of
/// at most [`PIECE`] bytes, a compressed file decoded as one piece. It
/// keeps the piece it made last.
pub struct AddedData<'s> {
    c: Container<'s>,
    files: Vec<AddedFile>,
    pieces: Vec<Piece>,
    ranges: Vec<(u64, u64)>,
    last: RefCell<Option<(usize, Rc<Vec<u8>>)>>,
}

impl<'s> AddedData<'s> {
    /// The data of `files` of the container in `source`, each at the
    /// blocks `placed` gives it.
    pub fn new(
        source: &'s dyn super::super::Source,
        files: &[AddedFile],
        placed: &Placed,
    ) -> Result<AddedData<'s>, String> {
        let c = Container::open(source)?;
        let bs = u64::from(c.block_size);
        let per = (PIECE / bs).max(1);
        let mut pieces = Vec::new();
        let mut ranges = Vec::new();
        for (i, (f, &(_, first, blocks))) in files.iter().zip(placed).enumerate() {
            let extents = match &f.data {
                Data::Plain(extents) => extents,
                Data::Packed(_) => {
                    pieces.push(Piece::Decoded(i));
                    ranges.push((first, blocks));
                    continue;
                }
            };
            // The blocks of the file in its container, in the file's order.
            let mut runs: Vec<(u64, u64)> = extents
                .iter()
                .map(|&(_, len, phys)| (phys, len / bs))
                .collect();
            runs.reverse();
            let mut done = 0;
            while done < blocks {
                let take = per.min(blocks - done);
                let mut from = Vec::new();
                let mut left = take;
                while left > 0 {
                    let Some((phys, count)) = runs.pop() else {
                        return Err(format!(
                            "{}: fewer blocks of extents than its {blocks} blocks",
                            f.name
                        ));
                    };
                    let n = count.min(left);
                    from.push((phys, n));
                    if n < count {
                        runs.push((phys + n, count - n));
                    }
                    left -= n;
                }
                pieces.push(Piece::Blocks(from));
                ranges.push((first + done, take));
                done += take;
            }
        }
        Ok(AddedData {
            c,
            files: files.to_vec(),
            pieces,
            ranges,
            last: RefCell::new(None),
        })
    }
}

impl Made for AddedData<'_> {
    fn ranges(&self) -> &[(u64, u64)] {
        &self.ranges
    }

    fn bytes(&self, index: usize) -> Result<Rc<Vec<u8>>, String> {
        if let Some((at, data)) = &*self.last.borrow()
            && *at == index
        {
            return Ok(data.clone());
        }
        let piece = self
            .pieces
            .get(index)
            .ok_or_else(|| format!("no added piece {index}"))?;
        let data = match piece {
            Piece::Decoded(i) => {
                let f = &self.files[*i];
                match &f.data {
                    Data::Packed(file) => f.decoded(file, &self.c)?,
                    Data::Plain(_) => return Err(format!("{}: not a compressed file", f.name)),
                }
            }
            Piece::Blocks(from) => {
                let bs = u64::from(self.c.block_size);
                // The reader reads an object of a limited size in one piece.
                let most = (super::super::container::MAX_OBJECT / bs).max(1);
                let mut data = Vec::new();
                for &(phys, count) in from {
                    let mut done = 0;
                    while done < count {
                        let n = most.min(count - done);
                        data.extend(self.c.bytes(phys + done, n * bs)?);
                        done += n;
                    }
                }
                data
            }
        };
        let data = Rc::new(data);
        *self.last.borrow_mut() = Some((index, data.clone()));
        Ok(data)
    }
}

/// What hashes the plain files of [`hashes`]: from each stream's extents
/// in the container the files come from (stream to logical offset, block
/// and count), the file data hash records.
pub type HashPlain<'a> =
    dyn FnMut(&BTreeMap<u64, Vec<(u64, u64, u64)>>) -> Result<Vec<Record>, String> + 'a;

/// The file data hashes of the placed files, from their data in the
/// container they come from: a plain file through `plain`, which hashes
/// streams by their extents there, a compressed file from its decoded
/// data through `whole`.
pub fn hashes(
    added: &Added<'_, '_>,
    placed: &Placed,
    plain: &mut HashPlain<'_>,
    whole: &mut dyn FnMut(u64, &[u8]) -> Vec<Record>,
) -> Result<Vec<Record>, String> {
    let mut from = BTreeMap::new();
    let mut out = Vec::new();
    for (f, &(id, _, _)) in added.files.iter().zip(placed) {
        match &f.data {
            Data::Plain(extents) => {
                from.insert(id, extents.clone());
            }
            Data::Packed(file) => out.extend(whole(id, &f.decoded(file, added.c)?)),
        }
    }
    out.extend(plain(&from)?);
    Ok(out)
}

/// The file extents of the placed files, by stream, in the form
/// [`super::reseal`] keeps them: one extent of whole blocks each.
pub fn extents_of(placed: &Placed, bs: u32) -> BTreeMap<u64, Vec<(u64, u64, u64)>> {
    placed
        .iter()
        .map(|&(id, first, blocks)| (id, vec![(0, blocks * u64::from(bs), first)]))
        .collect()
}
