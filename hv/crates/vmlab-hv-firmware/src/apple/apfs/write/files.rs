//! The file records of a writable volume (AW6; the reference, pages 72 to
//! 116). Part 1 (card MC12c-w1): the inodes of directories and files, their
//! directory entries with the name hash, the sibling links and sibling maps
//! of hard links, and the directory stats of a directory that keeps them.
//! Part 2 (card MC12c-w2): the data stream of a file, its dstream-id
//! record, extended attributes embedded or in a data stream of their own;
//! [`layout`] gives the streams to [`super::volume`], which places them in
//! blocks of the space manager and writes their file extents and the
//! extent-reference tree.
//!
//! Where the reference gives a layout and no rule, the writer follows the
//! facts of apfsprogs (MQ13, nothing copied), each named where it is used:
//!
//! - every inode carries INO_EXT_TYPE_NAME, the name of its primary link,
//!   flagged XF_DO_NOT_COPY (apfsck `free_inode_names` asks it of every
//!   inode, page 76 of hard links only; O37);
//! - the root and the private directory are named `root` and `private-dir`
//!   by entries in ROOT_DIR_PARENT, both with that parent (mkapfs, apfsck
//!   `parse_dentry_record`; O28);
//! - the sibling identifiers come from the pool of inode numbers, after
//!   every inode, and the primary link is the entry with the lowest one,
//!   which is the file's first (page 115, apfsck `parse_sibling_record`);
//!   a file of one link has no sibling records (apfsck `free_inode_names`);
//!   DREC_EXT_TYPE_SIBLING_ID is flagged zero (linux-apfs-rw);
//! - a directory that keeps directory stats has INODE_MAINTAIN_DIR_STATS
//!   and INO_EXT_TYPE_DIR_STATS_KEY, flagged XF_SYSTEM_FIELD and
//!   XF_DO_NOT_COPY; each directory below it keeps the same stats, and the
//!   one it starts at has INODE_DIR_STATS_ORIGIN (apfsck
//!   `collect_dirstats`, `read_dir_stats_xfield`); the identifier of the
//!   stats is the origin's inode number, and `chained_key` and `gen_count`
//!   are zero (O38);
//! - a file with data has INO_EXT_TYPE_DSTREAM, flagged XF_SYSTEM_FIELD
//!   (apfsck `parse_inode_xfields`), its stream identified by the inode
//!   number (linux-apfs-rw `apfs_build_inode_val`), with a dstream-id record
//!   of reference count 1 (linux-apfs-rw `apfs_create_dstream_rec`); a file
//!   of no data has no data stream (O45);
//! - an extended attribute's stream takes the next identifier of the pool,
//!   after every inode and sibling (linux-apfs-rw `apfs_create_xattr_dstream`),
//!   has no dstream-id record and one user (apfsck `check_dstream_stats`);
//!   a value above XATTR_MAX_EMBEDDED_SIZE goes to a stream, a smaller one is
//!   embedded unless the caller asks for a stream (O46); its name is at most
//!   [`XATTR_NAME_MAX`] bytes with its null character (apfsck
//!   `read_xattr_key`); the names apfsck gives a meaning to are refused (O47);
//! - `total_bytes_written` of a stream is its size and `total_bytes_read`
//!   zero, as a stream written once and never read (O48);
//! - a symbolic link is an inode of the type S_IFLNK with no data stream,
//!   its target in the attribute `com.apple.fs.symlink`, embedded, with
//!   its null character (page 84; apfsck `parse_xattr_record`,
//!   `check_inode_stats`; card MC12j, stop S25).
//!
//! A name is null-terminated UTF-8 of at most [`NAME_MAX`] bytes, not `.`
//! or `..` and without `/`. On a volume whose keys are hashed, two names of
//! one directory that normalise the same (folded on a case-insensitive
//! volume) are the same name, and the writer refuses the second.

use std::collections::{BTreeMap, HashMap};

use super::super::check::{fail, rules};
use super::super::unicode;
use super::super::volume::{
    APFS_TYPE_DIR_REC, APFS_TYPE_DIR_STATS, APFS_TYPE_SIBLING_LINK, APFS_TYPE_SIBLING_MAP,
    DREC_EXT_TYPE_SIBLING_ID, DREC_VAL_LEN, INO_EXT_TYPE_DIR_STATS_KEY, INO_EXT_TYPE_NAME,
    INODE_DIR_STATS_ORIGIN, INODE_MAINTAIN_DIR_STATS, INODE_VAL_LEN, J_DREC_HASH_SHIFT,
    MIN_USER_INO_NUM, NAME_MAX, PRIV_DIR_INO_NUM, ROOT_DIR_INO_NUM, ROOT_DIR_PARENT, S_IFDIR,
    S_IFLNK, S_IFMT, S_IFREG,
};
use super::super::volume::{
    APFS_TYPE_DSTREAM_ID, APFS_TYPE_XATTR, DSTREAM_LEN, INO_EXT_TYPE_DSTREAM, XATTR_DATA_EMBEDDED,
    XATTR_DATA_STREAM, XATTR_MAX_EMBEDDED_SIZE, XATTR_NAME_MAX,
};
use super::volume::jkey;
use super::{put16, put32, put64};

/// `XF_DO_NOT_COPY` and `XF_SYSTEM_FIELD` (page 113).
pub const XF_DO_NOT_COPY: u8 = 0x02;
pub const XF_SYSTEM_FIELD: u8 = 0x20;

/// Records of a file-system tree: keys and values.
pub type Records = Vec<(Vec<u8>, Vec<u8>)>;

/// How a volume names its files: whether its directory entry keys are
/// hashed (O4) and whether it folds case.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Naming {
    pub case_insensitive: bool,
    pub hashed: bool,
}

/// What a path of the tree is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileKind {
    Dir,
    /// A regular file, of the spec's `data`.
    File,
    /// One more hard link to the file at this path, given earlier.
    Link(String),
    /// A symbolic link to this target: an inode of the type S_IFLNK whose
    /// attribute [`SYMLINK_EA_NAME`] holds the target with its null
    /// character, embedded (page 84; apfsck `check_inode_stats` asks the
    /// attribute of every such inode and of no other).
    Symlink(String),
}

/// `SYMLINK_EA_NAME` (page 84): the attribute of a symbolic link's target.
pub const SYMLINK_EA_NAME: &str = "com.apple.fs.symlink";

/// One path of the tree, its parts separated by `/`, from the root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileSpec {
    pub path: String,
    pub kind: FileKind,
    /// The permission bits; the file type comes from the kind.
    pub mode: u16,
    pub owner: u32,
    pub group: u32,
    /// A directory whose stats start here (INODE_DIR_STATS_ORIGIN).
    pub dir_stats: bool,
    /// The content of a file; a file of none has no data stream (O45).
    pub data: Vec<u8>,
    /// The size of a file whose content the writer does not hold: it gives
    /// the file its size and its blocks, and the caller writes the bytes
    /// ([`super::outside`]). Zero for every other file; `data` is empty
    /// beside it.
    pub outside: u64,
    /// The most blocks one file extent of the file's data covers; `None`
    /// for one extent per physically contiguous run.
    pub extent_blocks: Option<u64>,
    /// The extended attributes of a file or a directory, in any order.
    pub xattrs: Vec<XattrSpec>,
    /// `bsd_flags` of the inode (page 74): the flags of chflags(2).
    pub bsd_flags: u32,
}

/// The names apfsck gives a meaning of its own (`parse_xattr_record`):
/// the writer writes none of them (O47).
pub const SPECIAL_XATTRS: [&str; 5] = [
    "com.apple.fs.symlink",
    "com.apple.decmpfs",
    "com.apple.ResourceFork",
    "com.apple.system.Security",
    "com.apple.FinderInfo",
];

/// One extended attribute (page 82).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XattrSpec {
    pub name: String,
    pub value: Vec<u8>,
    /// In a data stream of its own rather than embedded in the record.
    pub stream: bool,
}

impl XattrSpec {
    /// An attribute embedded when its value fits XATTR_MAX_EMBEDDED_SIZE,
    /// else in a stream (O46).
    pub fn new(name: &str, value: &[u8]) -> XattrSpec {
        XattrSpec {
            name: name.to_string(),
            value: value.to_vec(),
            stream: value.len() > XATTR_MAX_EMBEDDED_SIZE,
        }
    }
}

/// A data stream the volume writer places: its identifier, its data, and
/// the most blocks one of its file extents covers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stream {
    pub id: u64,
    pub data: Vec<u8>,
    /// [`FileSpec::outside`].
    pub outside: u64,
    pub extent_blocks: Option<u64>,
}

impl Stream {
    /// The size of the stream in bytes.
    pub fn size(&self) -> u64 {
        self.outside.max(self.data.len() as u64)
    }
}

/// The records of a volume's files and the streams that hold their data,
/// which have no file extent yet.
#[derive(Clone, Debug, Default)]
pub struct Layout {
    pub records: Records,
    pub streams: Vec<Stream>,
}

impl FileSpec {
    pub fn dir(path: &str) -> FileSpec {
        FileSpec {
            path: path.to_string(),
            kind: FileKind::Dir,
            mode: 0o755,
            owner: 0,
            group: 0,
            dir_stats: false,
            data: Vec::new(),
            outside: 0,
            extent_blocks: None,
            xattrs: Vec::new(),
            bsd_flags: 0,
        }
    }

    pub fn file(path: &str) -> FileSpec {
        FileSpec {
            kind: FileKind::File,
            mode: 0o644,
            ..FileSpec::dir(path)
        }
    }

    /// A regular file of `data`.
    pub fn with_data(path: &str, data: &[u8]) -> FileSpec {
        FileSpec {
            data: data.to_vec(),
            ..FileSpec::file(path)
        }
    }

    pub fn link(path: &str, target: &str) -> FileSpec {
        FileSpec {
            kind: FileKind::Link(target.to_string()),
            ..FileSpec::file(path)
        }
    }

    /// A symbolic link to `target`, mode 0755 as symlink(2) makes one.
    pub fn symlink(path: &str, target: &str) -> FileSpec {
        FileSpec {
            kind: FileKind::Symlink(target.to_string()),
            mode: 0o755,
            ..FileSpec::file(path)
        }
    }
}

/// The key of a directory entry in `parent` (page 78): hashed with the
/// name's hash (page 79, U1 to U4) or plain, as the volume names.
pub fn drec_key(parent: u64, name: &str, naming: Naming) -> Vec<u8> {
    let len = name.len() + 1;
    let mut k = jkey(parent, APFS_TYPE_DIR_REC);
    if naming.hashed {
        let hash = unicode::hash(name, naming.case_insensitive);
        k.extend((len as u32 | (hash << J_DREC_HASH_SHIFT)).to_le_bytes());
    } else {
        k.extend((len as u16).to_le_bytes());
    }
    k.extend(name.as_bytes());
    k.push(0);
    k
}

/// The extended fields `(type, flags, data)` as an `xf_blob_t` (page 108):
/// the data after the array of x_field_t, each field's padded to eight
/// bytes, and `xf_used_data` counting the padded data alone (O7). No field
/// gives an empty blob.
pub fn xf_blob(fields: &[(u8, u8, Vec<u8>)]) -> Vec<u8> {
    if fields.is_empty() {
        return Vec::new();
    }
    let used: usize = fields.iter().map(|f| f.2.len().next_multiple_of(8)).sum();
    let mut b = vec![0u8; 4];
    put16(&mut b, 0, fields.len() as u16);
    put16(&mut b, 2, used as u16);
    for (t, flags, data) in fields {
        b.push(*t);
        b.push(*flags);
        b.extend((data.len() as u16).to_le_bytes());
    }
    for (_, _, data) in fields {
        let at = b.len();
        b.extend(data);
        b.resize(at + data.len().next_multiple_of(8), 0);
    }
    b
}

/// A name with its null character.
fn with_nul(name: &str) -> Vec<u8> {
    let mut n = name.as_bytes().to_vec();
    n.push(0);
    n
}

/// The `j_dstream_t` of a stream of `size` bytes in blocks of `bs`
/// (page 106, O48). Its `default_crypto_id` (page 107) is zero, which
/// `fsck_apfs` asks for on an unencrypted volume, the only kind the writer
/// makes (card #3020).
pub fn dstream(size: u64, bs: u32) -> Vec<u8> {
    let mut d = vec![0u8; DSTREAM_LEN];
    put64(&mut d, 0, size);
    put64(&mut d, 8, size.next_multiple_of(u64::from(bs)));
    put64(&mut d, 24, size);
    d
}

/// The key of an extended attribute of `id` named `name` (page 82).
pub fn xattr_key(id: u64, name: &str) -> Vec<u8> {
    let mut k = jkey(id, APFS_TYPE_XATTR);
    k.extend((name.len() as u16 + 1).to_le_bytes());
    k.extend(with_nul(name));
    k
}

/// Why an extended attribute cannot be written, or `None`.
fn bad_xattr(x: &XattrSpec) -> Option<String> {
    if x.name.is_empty() || x.name.contains('\0') {
        return Some(format!(
            "an extended attribute named {:?}: empty, or with a null character",
            x.name
        ));
    }
    if x.name.len() + 1 > XATTR_NAME_MAX {
        return Some(fail(
            &rules::XATTR,
            format!("an extended attribute name of {} bytes", x.name.len()),
        ));
    }
    if SPECIAL_XATTRS.contains(&x.name.as_str()) {
        return Some(format!(
            "the extended attribute {:?}, which has a meaning the writer does not give (O47)",
            x.name
        ));
    }
    if !x.stream && x.value.len() > XATTR_MAX_EMBEDDED_SIZE {
        return Some(fail(
            &rules::XATTR,
            format!(
                "an embedded value of {} bytes in {:?}",
                x.value.len(),
                x.name
            ),
        ));
    }
    None
}

/// One inode of the tree.
struct Node {
    id: u64,
    dir: bool,
    mode: u16,
    owner: u32,
    group: u32,
    /// The entries that name it, `(directory, name)`, the primary first.
    entries: Vec<(u64, String)>,
    /// For a directory: the entries in it.
    children: u64,
    /// The identifier of the stats it keeps, and whether they start here.
    stats: Option<(u64, bool)>,
    data: Vec<u8>,
    outside: u64,
    extent_blocks: Option<u64>,
    xattrs: Vec<XattrSpec>,
    bsd_flags: u32,
    /// The target of a symbolic link.
    symlink: Option<String>,
}

impl Node {
    /// The size of the file's content.
    fn size(&self) -> u64 {
        self.outside.max(self.data.len() as u64)
    }

    /// The file type of the inode's mode.
    fn file_type(&self) -> u16 {
        if self.dir {
            S_IFDIR
        } else if self.symlink.is_some() {
            S_IFLNK
        } else {
            S_IFREG
        }
    }
}

/// Why a name cannot be a name of the volume, or `None`.
fn bad_name(name: &str, naming: Naming) -> Option<String> {
    if name.is_empty() || name == "." || name == ".." {
        return Some("an empty name, `.` or `..`".into());
    }
    if name.contains('\0') {
        return Some("a name with a null character".into());
    }
    if name.len() > NAME_MAX {
        return Some(fail(
            &rules::NAME_LENGTH,
            format!("a name of {} bytes", name.len()),
        ));
    }
    if naming.hashed && naming.case_insensitive && name.chars().any(unicode::fold_unsettled) {
        return Some(format!(
            "a name with a character whose folding apfsprogs does not settle (U3): {name:?}"
        ));
    }
    None
}

/// The name as the volume compares names: its bytes, or, on a volume with
/// hashed keys, its normalised characters.
fn compared(name: &str, naming: Naming) -> Vec<u32> {
    if naming.hashed {
        unicode::normalize(name, naming.case_insensitive)
    } else {
        name.bytes().map(u32::from).collect()
    }
}

/// The records of a volume holding `files` of no data and no attribute
/// stream, with the root and the private directory, every timestamp
/// `time`. The records are in no order.
pub fn records(files: &[FileSpec], naming: Naming, time: u64) -> Result<Records, String> {
    let l = layout(files, naming, time, 4096)?;
    if !l.streams.is_empty() {
        return Err("files with data need the volume writer to place them".into());
    }
    Ok(l.records)
}

/// The records of a volume holding `files` in blocks of `block_size`, and
/// the streams of their data, with the root and the private directory,
/// every timestamp `time`. The records are in no order and hold no file
/// extent.
pub fn layout(
    files: &[FileSpec],
    naming: Naming,
    time: u64,
    block_size: u32,
) -> Result<Layout, String> {
    let mut nodes: Vec<Node> = Vec::new();
    let mut index: HashMap<u64, usize> = HashMap::new();
    // (directory, compared name) -> inode
    let mut names: HashMap<(u64, Vec<u32>), u64> = HashMap::new();
    // The path of each item, as given, to its inode.
    let mut paths: HashMap<Vec<String>, u64> = HashMap::new();
    for (id, name) in [
        (ROOT_DIR_INO_NUM, "root"),
        (PRIV_DIR_INO_NUM, "private-dir"),
    ] {
        index.insert(id, nodes.len());
        nodes.push(Node {
            id,
            dir: true,
            mode: if id == ROOT_DIR_INO_NUM { 0o755 } else { 0o700 },
            owner: 0,
            group: 0,
            entries: vec![(ROOT_DIR_PARENT, name.to_string())],
            children: 0,
            stats: None,
            data: Vec::new(),
            outside: 0,
            extent_blocks: None,
            xattrs: Vec::new(),
            bsd_flags: 0,
            symlink: None,
        });
    }
    let mut next = MIN_USER_INO_NUM;
    let split = |p: &str| -> Vec<String> {
        p.split('/')
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    };
    for f in files {
        let parts = split(&f.path);
        let Some((name, dir_parts)) = parts.split_last() else {
            return Err(format!("the path {:?} names the root", f.path));
        };
        if let Some(why) = bad_name(name, naming) {
            return Err(format!("{:?}: {why}", f.path));
        }
        let mut xnames = std::collections::HashSet::new();
        for x in &f.xattrs {
            if let Some(why) = bad_xattr(x) {
                return Err(format!("{:?}: {why}", f.path));
            }
            if !xnames.insert(&x.name) {
                return Err(format!(
                    "{:?}: two extended attributes named {:?}",
                    f.path, x.name
                ));
            }
        }
        if f.outside != 0 && (f.kind != FileKind::File || !f.data.is_empty()) {
            return Err(format!(
                "{:?}: content from outside is for a regular file with no data of its own",
                f.path
            ));
        }
        if f.extent_blocks == Some(0) {
            return Err(format!("{:?}: file extents of no block", f.path));
        }
        let parent = if dir_parts.is_empty() {
            ROOT_DIR_INO_NUM
        } else {
            *paths
                .get(dir_parts)
                .filter(|id| nodes[index[id]].dir)
                .ok_or_else(|| {
                    format!(
                        "{:?}: no directory {:?} before it",
                        f.path,
                        dir_parts.join("/")
                    )
                })?
        };
        let key = (parent, compared(name, naming));
        if let Some(other) = names.get(&key) {
            return Err(fail(
                &rules::NAME_UNIQUE,
                format!(
                    "{:?}: its directory names inode {other} by a name the volume takes as the same",
                    f.path
                ),
            ));
        }
        let id = match &f.kind {
            FileKind::Link(target) => {
                if !f.data.is_empty() || !f.xattrs.is_empty() {
                    return Err(format!(
                        "{:?}: a hard link has the data and attributes of {target:?}",
                        f.path
                    ));
                }
                let id = *paths
                    .get(&split(target))
                    .ok_or_else(|| format!("{:?}: no file {target:?} before it", f.path))?;
                let node = &mut nodes[index[&id]];
                if node.dir {
                    return Err(fail(
                        &rules::DIR_LINKS,
                        format!("{:?}: a hard link to the directory {target:?}", f.path),
                    ));
                }
                node.entries.push((parent, name.clone()));
                id
            }
            kind => {
                let id = next;
                next += 1;
                let dir = *kind == FileKind::Dir;
                if f.dir_stats && !dir {
                    return Err(format!("{:?}: directory stats on a file", f.path));
                }
                if dir && !f.data.is_empty() {
                    return Err(format!("{:?}: data in a directory", f.path));
                }
                let symlink = match kind {
                    FileKind::Symlink(target) => {
                        if !f.data.is_empty() {
                            return Err(format!("{:?}: data in a symbolic link", f.path));
                        }
                        if target.is_empty() || target.contains('\0') {
                            return Err(format!(
                                "{:?}: a symbolic link to {target:?}: empty, or with a null character",
                                f.path
                            ));
                        }
                        if target.len() + 1 > XATTR_MAX_EMBEDDED_SIZE {
                            return Err(fail(
                                &rules::XATTR,
                                format!(
                                    "{:?}: a symbolic link's target of {} bytes",
                                    f.path,
                                    target.len()
                                ),
                            ));
                        }
                        Some(target.clone())
                    }
                    _ => None,
                };
                // The stats of the parent, which a directory below it keeps
                // too (apfsck `collect_dirstats`).
                let inherited = nodes[index[&parent]].stats.map(|(s, _)| s);
                let stats = match (dir, f.dir_stats, inherited) {
                    (true, true, None) => Some((id, true)),
                    (true, true, Some(_)) => {
                        return Err(format!(
                            "{:?}: directory stats that start inside other stats (O38)",
                            f.path
                        ));
                    }
                    (true, false, Some(s)) => Some((s, false)),
                    _ => None,
                };
                index.insert(id, nodes.len());
                nodes.push(Node {
                    id,
                    dir,
                    mode: f.mode & !S_IFMT,
                    owner: f.owner,
                    group: f.group,
                    entries: vec![(parent, name.clone())],
                    children: 0,
                    stats,
                    data: f.data.clone(),
                    outside: f.outside,
                    extent_blocks: f.extent_blocks,
                    xattrs: f.xattrs.clone(),
                    bsd_flags: f.bsd_flags,
                    symlink,
                });
                id
            }
        };
        names.insert(key, id);
        paths.insert(parts.clone(), id);
        nodes[index[&parent]].children += 1;
    }

    // Sibling identifiers after every inode number (page 115).
    let mut siblings: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    for n in nodes.iter().filter(|n| !n.dir && n.entries.len() > 1) {
        let ids = (0..n.entries.len() as u64).map(|i| next + i).collect();
        next += n.entries.len() as u64;
        siblings.insert(n.id, ids);
    }

    // The stats: the entries of every directory that keeps them, and the
    // size of each file once for each entry of such a directory that names
    // it (page 81, O38).
    let mut stats: BTreeMap<u64, (u64, u64)> = BTreeMap::new();
    let stats_of: HashMap<u64, u64> = nodes
        .iter()
        .filter_map(|n| n.stats.map(|(s, _)| (n.id, s)))
        .collect();
    for n in &nodes {
        if let Some((s, _)) = n.stats {
            stats.entry(s).or_default().0 += n.children;
        }
        if !n.dir {
            for (dir, _) in &n.entries {
                if let Some(s) = stats_of.get(dir) {
                    stats.entry(*s).or_default().1 += n.size();
                }
            }
        }
    }

    let mut out = Vec::new();
    let mut streams = Vec::new();
    for n in &nodes {
        let (parent, name) = &n.entries[0];
        // The root's and the private directory's parent is
        // ROOT_DIR_PARENT (page 96, O28).
        let parent = *parent;
        let mut v = vec![0u8; INODE_VAL_LEN];
        put64(&mut v, 0, parent);
        put64(&mut v, 8, n.id);
        for at in [16, 24, 32, 40] {
            put64(&mut v, at, time);
        }
        let mut flags = 0;
        if let Some((_, origin)) = n.stats {
            flags |= INODE_MAINTAIN_DIR_STATS;
            if origin {
                flags |= INODE_DIR_STATS_ORIGIN;
            }
        }
        put64(&mut v, 48, flags);
        let count = if n.dir {
            n.children
        } else {
            n.entries.len() as u64
        };
        put32(&mut v, 56, count as u32);
        put32(&mut v, 68, n.bsd_flags);
        put32(&mut v, 72, n.owner);
        put32(&mut v, 76, n.group);
        put16(&mut v, 80, n.file_type() | n.mode);
        // The extended fields in the order of their types (O37).
        let mut fields = vec![(INO_EXT_TYPE_NAME, XF_DO_NOT_COPY, with_nul(name))];
        if n.size() != 0 {
            fields.push((
                INO_EXT_TYPE_DSTREAM,
                XF_SYSTEM_FIELD,
                dstream(n.size(), block_size),
            ));
            out.push((
                jkey(n.id, APFS_TYPE_DSTREAM_ID),
                1u32.to_le_bytes().to_vec(),
            ));
            streams.push(Stream {
                id: n.id,
                data: n.data.clone(),
                outside: n.outside,
                extent_blocks: n.extent_blocks,
            });
        }
        if let Some((s, _)) = n.stats {
            fields.push((
                INO_EXT_TYPE_DIR_STATS_KEY,
                XF_SYSTEM_FIELD | XF_DO_NOT_COPY,
                s.to_le_bytes().to_vec(),
            ));
        }
        v.extend(xf_blob(&fields));
        out.push((jkey(n.id, super::super::volume::APFS_TYPE_INODE), v));

        if let Some(target) = &n.symlink {
            let mut v = XATTR_DATA_EMBEDDED.to_le_bytes().to_vec();
            v.extend((target.len() as u16 + 1).to_le_bytes());
            v.extend(with_nul(target));
            out.push((xattr_key(n.id, SYMLINK_EA_NAME), v));
        }
        for x in &n.xattrs {
            let mut v = Vec::new();
            if x.stream {
                let id = next;
                next += 1;
                v.extend(XATTR_DATA_STREAM.to_le_bytes());
                v.extend((super::super::volume::XATTR_DSTREAM_LEN as u16).to_le_bytes());
                v.extend(id.to_le_bytes());
                v.extend(dstream(x.value.len() as u64, block_size));
                streams.push(Stream {
                    id,
                    data: x.value.clone(),
                    outside: 0,
                    extent_blocks: None,
                });
            } else {
                v.extend(XATTR_DATA_EMBEDDED.to_le_bytes());
                v.extend((x.value.len() as u16).to_le_bytes());
                v.extend(&x.value);
            }
            out.push((xattr_key(n.id, &x.name), v));
        }

        let sibs = siblings.get(&n.id);
        for (i, (dir, name)) in n.entries.iter().enumerate() {
            let mut d = vec![0u8; DREC_VAL_LEN];
            put64(&mut d, 0, n.id);
            put64(&mut d, 8, time);
            put16(&mut d, 16, n.file_type() >> 12);
            if let Some(ids) = sibs {
                let sib = ids[i];
                d.extend(xf_blob(&[(
                    DREC_EXT_TYPE_SIBLING_ID,
                    0,
                    sib.to_le_bytes().to_vec(),
                )]));
                let mut k = jkey(n.id, APFS_TYPE_SIBLING_LINK);
                k.extend(sib.to_le_bytes());
                let mut s = dir.to_le_bytes().to_vec();
                s.extend((name.len() as u16 + 1).to_le_bytes());
                s.extend(with_nul(name));
                out.push((k, s));
                out.push((
                    jkey(sib, APFS_TYPE_SIBLING_MAP),
                    n.id.to_le_bytes().to_vec(),
                ));
            }
            out.push((drec_key(*dir, name, naming), d));
        }
    }
    for (s, (children, size)) in stats {
        let mut v = vec![0u8; super::super::volume::DIR_STATS_VAL_LEN];
        put64(&mut v, 0, children);
        put64(&mut v, 8, size);
        out.push((jkey(s, APFS_TYPE_DIR_STATS), v));
    }
    Ok(Layout {
        records: out,
        streams,
    })
}
