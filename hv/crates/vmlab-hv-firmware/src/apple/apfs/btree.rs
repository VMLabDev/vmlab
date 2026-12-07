//! The B-tree node and its walks (the reference, pages 122 to 134).
//!
//! A node is `btree_node_phys_t`: the object header, then the flags, the
//! level, the key count and four locations, then the storage area. The
//! table of contents begins at `btn_table_space.off` in the storage area;
//! the key area follows it; values are counted back from the end of the
//! value area, which is the end of the node or, in a root node, the start
//! of the `btree_info_t` that ends it (pages 122 and 124).

use std::cmp::Ordering;
use std::collections::HashSet;

use super::object::Header;
use super::{u16_at, u32_at, u64_at};

/// The offset of `btn_data` (page 123): the header of 32 bytes, then
/// 2 + 2 + 4 bytes and four `nloc_t` of 4 bytes.
pub const DATA_START: usize = 56;
/// The size of `btree_info_t` (page 126).
pub const INFO_LEN: usize = 40;

pub const BTREE_UINT64_KEYS: u32 = 0x01;
pub const BTREE_SEQUENTIAL_INSERT: u32 = 0x02;
pub const BTREE_ALLOW_GHOSTS: u32 = 0x04;
pub const BTREE_EPHEMERAL: u32 = 0x08;
pub const BTREE_PHYSICAL: u32 = 0x10;
pub const BTREE_NONPERSISTENT: u32 = 0x20;
pub const BTREE_KV_NONALIGNED: u32 = 0x40;
pub const BTREE_HASHED: u32 = 0x80;
pub const BTREE_NOHEADER: u32 = 0x100;

pub const BTNODE_ROOT: u16 = 0x01;
pub const BTNODE_LEAF: u16 = 0x02;
pub const BTNODE_FIXED_KV_SIZE: u16 = 0x04;
pub const BTNODE_HASHED: u16 = 0x08;
pub const BTNODE_NOHEADER: u16 = 0x10;
pub const BTNODE_CHECK_KOFF_INVAL: u16 = 0x8000;

/// `BTOFF_INVALID` (page 128).
pub const BTOFF_INVALID: u16 = 0xffff;
/// `BTREE_NODE_HASH_SIZE_MAX` (page 127).
pub const HASH_SIZE_MAX: usize = 64;
/// The size of `btn_index_node_val_t` (page 127).
pub const INDEX_VAL_LEN: usize = 8 + HASH_SIZE_MAX;

/// The deepest tree the reader walks: a limit of the reader, not a rule of
/// the reference. Nodes of 4 KiB with the four entries page 133 demands of
/// a nonleaf node hold 4^16 leaves at this depth.
pub const MAX_LEVEL: u16 = 16;

/// `btree_info_t`, at the end of a root node (page 126).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Info {
    pub flags: u32,
    pub node_size: u32,
    pub key_size: u32,
    pub val_size: u32,
    pub longest_key: u32,
    pub longest_val: u32,
    pub key_count: u64,
    pub node_count: u64,
}

impl Info {
    fn read(bytes: &[u8]) -> Info {
        Info {
            flags: u32_at(bytes, 0),
            node_size: u32_at(bytes, 4),
            key_size: u32_at(bytes, 8),
            val_size: u32_at(bytes, 12),
            longest_key: u32_at(bytes, 16),
            longest_val: u32_at(bytes, 20),
            key_count: u64_at(bytes, 24),
            node_count: u64_at(bytes, 32),
        }
    }
}

/// An `nloc_t` (page 128).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Nloc {
    pub off: u16,
    pub len: u16,
}

impl Nloc {
    fn at(bytes: &[u8], at: usize) -> Nloc {
        Nloc {
            off: u16_at(bytes, at),
            len: u16_at(bytes, at + 2),
        }
    }
}

/// One entry of a node: its key, and its value, `None` for a ghost
/// (page 130). The offsets are into the node, for the checker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub key_at: usize,
    pub key: Vec<u8>,
    pub value_at: Option<usize>,
    pub value: Option<Vec<u8>>,
}

/// A node as the reader finds it.
#[derive(Clone, Debug)]
pub struct Node {
    pub bytes: Vec<u8>,
    /// `None` when the node is stored without a header (BTNODE_NOHEADER).
    pub header: Option<Header>,
    pub flags: u16,
    pub level: u16,
    pub nkeys: u32,
    pub table: Nloc,
    pub free: Nloc,
    pub key_free: Nloc,
    pub val_free: Nloc,
    /// The tree's information, in a root node only.
    pub info: Option<Info>,
}

impl Node {
    pub fn parse(bytes: Vec<u8>) -> Result<Node, String> {
        if bytes.len() < DATA_START {
            return Err(format!(
                "a B-tree node of {} bytes is shorter than its header",
                bytes.len()
            ));
        }
        let flags = u16_at(&bytes, 32);
        let header = if flags & BTNODE_NOHEADER != 0 {
            None
        } else {
            Some(Header::read(&bytes)?)
        };
        let info = if flags & BTNODE_ROOT != 0 {
            if bytes.len() < DATA_START + INFO_LEN {
                return Err("a root node too short for its btree_info_t".into());
            }
            Some(Info::read(&bytes[bytes.len() - INFO_LEN..]))
        } else {
            None
        };
        Ok(Node {
            flags,
            level: u16_at(&bytes, 34),
            nkeys: u32_at(&bytes, 36),
            table: Nloc::at(&bytes, 40),
            free: Nloc::at(&bytes, 44),
            key_free: Nloc::at(&bytes, 48),
            val_free: Nloc::at(&bytes, 52),
            header,
            info,
            bytes,
        })
    }

    pub fn is_root(&self) -> bool {
        self.flags & BTNODE_ROOT != 0
    }

    pub fn is_leaf(&self) -> bool {
        self.flags & BTNODE_LEAF != 0
    }

    /// Where the key area begins.
    pub fn key_start(&self) -> usize {
        DATA_START + usize::from(self.table.off) + usize::from(self.table.len)
    }

    /// Where the value area ends.
    pub fn value_end(&self) -> usize {
        if self.is_root() {
            self.bytes.len().saturating_sub(INFO_LEN)
        } else {
            self.bytes.len()
        }
    }

    /// The entries of the node, read with the tree's information. Every
    /// key and value lies inside the node, or the node is refused.
    pub fn entries(&self, tree: &Info) -> Result<Vec<Entry>, String> {
        let key_start = self.key_start();
        let value_end = self.value_end();
        if key_start > value_end {
            return Err(format!(
                "the table of contents ends at {key_start}, past the value area's end at {value_end}"
            ));
        }
        let fixed = self.flags & BTNODE_FIXED_KV_SIZE != 0;
        let entry_len = if fixed { 4 } else { 8 };
        let nkeys = self.nkeys as usize;
        if nkeys
            .checked_mul(entry_len)
            .is_none_or(|n| n > usize::from(self.table.len))
        {
            return Err(format!(
                "{} entries do not fit a table of contents of {} bytes",
                self.nkeys, self.table.len
            ));
        }
        let toc = DATA_START + usize::from(self.table.off);
        let mut out = Vec::with_capacity(nkeys);
        for i in 0..nkeys {
            let at = toc + i * entry_len;
            let (koff, klen, voff, vlen) = if fixed {
                let vlen = if self.level == 0 {
                    tree.val_size as usize
                } else if self.flags & BTNODE_HASHED != 0 {
                    INDEX_VAL_LEN
                } else {
                    8
                };
                (
                    usize::from(u16_at(&self.bytes, at)),
                    tree.key_size as usize,
                    u16_at(&self.bytes, at + 2),
                    vlen,
                )
            } else {
                (
                    usize::from(u16_at(&self.bytes, at)),
                    usize::from(u16_at(&self.bytes, at + 2)),
                    u16_at(&self.bytes, at + 4),
                    usize::from(u16_at(&self.bytes, at + 6)),
                )
            };
            let key_at = key_start + koff;
            if key_at + klen > value_end {
                return Err(format!(
                    "entry {i}: its key at {key_at}, {klen} bytes, leaves the node's storage"
                ));
            }
            let key = self.bytes[key_at..key_at + klen].to_vec();
            let (value_at, value) = if voff == BTOFF_INVALID {
                (None, None)
            } else {
                let voff = usize::from(voff);
                let start = value_end.checked_sub(voff).filter(|s| *s >= key_start);
                match start {
                    Some(start) if start + vlen <= value_end => {
                        (Some(start), Some(self.bytes[start..start + vlen].to_vec()))
                    }
                    _ => {
                        return Err(format!(
                            "entry {i}: its value at {voff} back from {value_end}, {vlen} bytes, leaves the node's storage"
                        ));
                    }
                }
            };
            out.push(Entry {
                key_at,
                key,
                value_at,
                value,
            });
        }
        Ok(out)
    }
}

/// Reads the node that a nonleaf entry names: its address, for the visited
/// set, and its bytes.
pub type Loader<'a> = dyn Fn(u64) -> Result<(u64, Vec<u8>), String> + 'a;

/// What a parent says of the child it names.
#[derive(Clone, Debug)]
pub struct Link {
    pub parent_level: u16,
    pub parent_subtype: Option<u32>,
    /// The parent's key for this child, and the key of the next child.
    pub lower: Vec<u8>,
    pub upper: Option<Vec<u8>>,
    /// The `binv_child_hash` field, when the parent is hashed.
    pub hash: Option<Vec<u8>>,
}

/// One node that a walk reaches.
pub struct Visit<'a> {
    pub addr: u64,
    pub node: &'a Node,
    pub entries: &'a [Entry],
    pub parent: Option<&'a Link>,
}

/// The tree's information from a root node, or the refusal.
pub fn root_info(root: &Node) -> Result<Info, String> {
    root.info
        .ok_or_else(|| "the root of a tree has no BTNODE_ROOT flag".to_string())
}

fn child_oid(entry: &Entry) -> Result<u64, String> {
    match &entry.value {
        Some(v) if v.len() >= 8 => Ok(u64_at(v, 0)),
        _ => Err("a nonleaf entry has no child identifier".into()),
    }
}

/// Walk every node of the tree whose root is at `root_addr`, root first,
/// children in order. The walk refuses a node it reached before, a child
/// whose level is not below its parent's, and a tree deeper than
/// [`MAX_LEVEL`]; everything else is for the visitor to judge.
pub fn walk(
    root_addr: u64,
    root: Vec<u8>,
    load: &Loader<'_>,
    visit: &mut dyn FnMut(&Visit<'_>) -> Result<(), String>,
) -> Result<(), String> {
    let node = Node::parse(root)?;
    let info = root_info(&node)?;
    if node.level > MAX_LEVEL {
        return Err(format!(
            "a tree of {} levels is deeper than the reader walks",
            node.level
        ));
    }
    let mut seen = HashSet::new();
    seen.insert(root_addr);
    walk_node(root_addr, &node, None, &info, load, visit, &mut seen)
}

fn walk_node(
    addr: u64,
    node: &Node,
    parent: Option<&Link>,
    info: &Info,
    load: &Loader<'_>,
    visit: &mut dyn FnMut(&Visit<'_>) -> Result<(), String>,
    seen: &mut HashSet<u64>,
) -> Result<(), String> {
    let entries = node.entries(info)?;
    visit(&Visit {
        addr,
        node,
        entries: &entries,
        parent,
    })?;
    if node.level == 0 {
        return Ok(());
    }
    for (i, entry) in entries.iter().enumerate() {
        let (child_addr, bytes) = load(child_oid(entry)?)?;
        if !seen.insert(child_addr) {
            return Err(format!(
                "the node at block {child_addr} is reached twice in one tree"
            ));
        }
        let child = Node::parse(bytes)?;
        if child.level >= node.level {
            return Err(format!(
                "a node of level {} is a child of a node of level {}",
                child.level, node.level
            ));
        }
        let hash = (node.flags & BTNODE_HASHED != 0)
            .then(|| entry.value.as_ref().map(|v| v[8.min(v.len())..].to_vec()))
            .flatten();
        let link = Link {
            parent_level: node.level,
            parent_subtype: node.header.map(|h| h.subtype),
            lower: entry.key.clone(),
            upper: entries.get(i + 1).map(|e| e.key.clone()),
            hash,
        };
        walk_node(child_addr, &child, Some(&link), info, load, visit, seen)?;
    }
    Ok(())
}

/// Visit the leaf entries whose keys `cmp` calls `Equal`, in order: `cmp`
/// tells where a key lies against the range sought (`Less` below it,
/// `Greater` above it). A nonleaf entry's key is the least key of its
/// child, so a child is skipped when the next child's key is below the
/// range or its own key is above it. `found` returns `false` to stop.
pub fn range(
    root_addr: u64,
    root: Vec<u8>,
    load: &Loader<'_>,
    cmp: &dyn Fn(&[u8]) -> Ordering,
    found: &mut dyn FnMut(&Entry) -> Result<bool, String>,
) -> Result<(), String> {
    let node = Node::parse(root)?;
    let info = root_info(&node)?;
    if node.level > MAX_LEVEL {
        return Err(format!(
            "a tree of {} levels is deeper than the reader walks",
            node.level
        ));
    }
    let mut seen = HashSet::new();
    seen.insert(root_addr);
    range_node(&node, &info, load, cmp, found, &mut seen).map(|_| ())
}

fn range_node(
    node: &Node,
    info: &Info,
    load: &Loader<'_>,
    cmp: &dyn Fn(&[u8]) -> Ordering,
    found: &mut dyn FnMut(&Entry) -> Result<bool, String>,
    seen: &mut HashSet<u64>,
) -> Result<bool, String> {
    let entries = node.entries(info)?;
    if node.level == 0 {
        for entry in &entries {
            match cmp(&entry.key) {
                Ordering::Less => {}
                Ordering::Equal => {
                    if !found(entry)? {
                        return Ok(false);
                    }
                }
                Ordering::Greater => return Ok(false),
            }
        }
        return Ok(true);
    }
    for (i, entry) in entries.iter().enumerate() {
        if cmp(&entry.key) == Ordering::Greater {
            return Ok(false);
        }
        if let Some(next) = entries.get(i + 1)
            && cmp(&next.key) == Ordering::Less
        {
            continue;
        }
        let (child_addr, bytes) = load(child_oid(entry)?)?;
        if !seen.insert(child_addr) {
            return Err(format!(
                "the node at block {child_addr} is reached twice in one tree"
            ));
        }
        let child = Node::parse(bytes)?;
        if child.level >= node.level {
            return Err(format!(
                "a node of level {} is a child of a node of level {}",
                child.level, node.level
            ));
        }
        if !range_node(&child, info, load, cmp, found, seen)? {
            return Ok(false);
        }
    }
    Ok(true)
}
