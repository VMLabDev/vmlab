//! The file records of a writable volume, part 1 (AW6, card MC12c-w1;
//! the reference, pages 72 to 81, 108 to 116): the inodes of directories and
//! empty files, their directory entries with the name hash, the sibling
//! links and sibling maps of hard links, and the directory stats of a
//! directory that keeps them. Data streams, extents and extended attributes
//! are part 2 (MC12d).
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
//!   are zero (O38).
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
    S_IFMT, S_IFREG,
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
    /// An empty regular file.
    File,
    /// One more hard link to the file at this path, given earlier.
    Link(String),
}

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
        }
    }

    pub fn file(path: &str) -> FileSpec {
        FileSpec {
            kind: FileKind::File,
            mode: 0o644,
            ..FileSpec::dir(path)
        }
    }

    pub fn link(path: &str, target: &str) -> FileSpec {
        FileSpec {
            kind: FileKind::Link(target.to_string()),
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

/// The records of a volume holding `files`, with the root and the private
/// directory, every timestamp `time`. The records are in no order.
pub fn records(files: &[FileSpec], naming: Naming, time: u64) -> Result<Records, String> {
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
    // sizes of the files in them, which are empty here (page 81).
    let mut stats: BTreeMap<u64, u64> = BTreeMap::new();
    for n in nodes.iter().filter(|n| n.dir) {
        if let Some((s, _)) = n.stats {
            *stats.entry(s).or_default() += n.children;
        }
    }

    let mut out = Vec::new();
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
        put32(&mut v, 72, n.owner);
        put32(&mut v, 76, n.group);
        put16(&mut v, 80, if n.dir { S_IFDIR } else { S_IFREG } | n.mode);
        // The extended fields in the order of their types (O37).
        let mut fields = vec![(INO_EXT_TYPE_NAME, XF_DO_NOT_COPY, with_nul(name))];
        if let Some((s, _)) = n.stats {
            fields.push((
                INO_EXT_TYPE_DIR_STATS_KEY,
                XF_SYSTEM_FIELD | XF_DO_NOT_COPY,
                s.to_le_bytes().to_vec(),
            ));
        }
        v.extend(xf_blob(&fields));
        out.push((jkey(n.id, super::super::volume::APFS_TYPE_INODE), v));

        let sibs = siblings.get(&n.id);
        for (i, (dir, name)) in n.entries.iter().enumerate() {
            let mut d = vec![0u8; DREC_VAL_LEN];
            put64(&mut d, 0, n.id);
            put64(&mut d, 8, time);
            put16(&mut d, 16, if n.dir { S_IFDIR } else { S_IFREG } >> 12);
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
    for (s, children) in stats {
        let mut v = vec![0u8; super::super::volume::DIR_STATS_VAL_LEN];
        put64(&mut v, 0, children);
        out.push((jkey(s, APFS_TYPE_DIR_STATS), v));
    }
    Ok(out)
}
