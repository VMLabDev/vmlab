//! The B-tree writer (AW4; the reference, pages 122 to 134): a tree of one
//! or several levels from sorted records, with fixed or variable keys and
//! values, and the `btree_info_t` at the end of its root.
//!
//! The tree is built from the leaves up. The records are packed into
//! leaves in their order; the first key of each node and its identifier
//! become a record of the level above, until one node holds them all and
//! becomes the root. A root keeps `btree_info_t` in its last bytes (page
//! 126), so it holds less than another node.
//!
//! **A node a driver can insert into** (card MC12j, #2831, stop S26,
//! measured by a boot: the 13.5 driver could not insert a directory entry
//! into a tree whose nodes this writer had filled to the last byte, with
//! a table of contents of exactly its entries; "unable allocate space
//! that should be there", error 28). Apple's implementation splits a node
//! before it descends past it (page 134, the note on
//! BTREE_NODE_MIN_ENTRY_COUNT) and grows the table of contents by
//! BTREE_TOC_ENTRY_INCREMENT entries at a time (page 131), so it counts
//! on room that a node of its own always has. The writer leaves that
//! room ([`Slack`]):
//!
//! - the table of contents of a node of variable sizes has room for its
//!   entries rounded up to [`TOC_ENTRY_INCREMENT`], and one increment at
//!   least (linux-apfs-rw `apfs_node_min_table_size`, `apfs_copy_record_range`);
//! - the table of a node of fixed sizes has room for every entry the node
//!   can hold (page 125, the note; mkapfs `min_table_size`), and the node
//!   is filled to three quarters of them. The values of a nonleaf node are
//!   eight bytes, so it holds more entries than a leaf and its table is
//!   longer: `fsck_apfs` refuses the table of a leaf there (card #3020);
//! - a node of variable sizes keeps free the bytes of one more entry of
//!   the longest key a tree of its node size may hold
//!   ([`key_max_size`], page 134) with one more increment of the table,
//!   unless one record alone takes more.
//!
//! The hashed tree of a sealed volume is not written to by a driver, and
//! its nodes stay as full as their storage area allows.
//!
//! A node's layout is the one page 124 draws: the table of contents at the
//! start of the storage area (`kvoff_t` in a node with
//! BTNODE_FIXED_KV_SIZE, `kvloc_t` otherwise), the keys after it, the
//! values counted back from the end of the value area, and the shared
//! free space between. Keys and values are aligned to eight bytes
//! (BTREE_KV_NONALIGNED is never set, page 129). Both free lists are empty
//! (`BTOFF_INVALID`, page 128). A nonleaf node's value is the child's
//! identifier, `oid_t` (page 125), also in a tree of fixed sizes, whose
//! value size is that of its leaves (page 126).
//!
//! The file-system tree of a sealed volume ([`TreeSpec::hashed`], card
//! MC12d, #2787; pages 127, 130 and 131) is hashed and has no headers: each
//! node starts with 32 zero bytes where the object header would be
//! (BTREE_NOHEADER, BTNODE_NOHEADER), and a nonleaf node's value is a
//! `btn_index_node_val_t`: the child's identifier and the hash of the whole
//! child node (BTREE_HASHED, BTNODE_HASHED). The identifier there is the
//! child's less the root's (O21), so the root's is given before the tree
//! is built and every other node's lies above it. Every node of such a
//! tree carries BTNODE_HASHED, the leaves too, as the sealed volumes of the
//! restore image do (MC12d, measured: counts of node flags).
//!
//! What this writer does not write: ghosts.

use super::super::btree::{
    BTNODE_FIXED_KV_SIZE, BTNODE_HASHED, BTNODE_LEAF, BTNODE_NOHEADER, BTNODE_ROOT, BTOFF_INVALID,
    BTREE_EPHEMERAL, BTREE_HASHED, BTREE_NOHEADER, BTREE_PHYSICAL, DATA_START, INFO_LEN, MAX_LEVEL,
};
use super::super::object::{
    self, OBJ_EPHEMERAL, OBJ_PHYSICAL, OBJECT_TYPE_BTREE, OBJECT_TYPE_BTREE_NODE, Storage,
};
use super::super::volume::HashType;
use super::{put16, put32, put64};

/// What a tree is.
#[derive(Clone, Copy, Debug)]
pub struct TreeSpec {
    /// `bt_node_size`: every node is this many bytes.
    pub node_size: usize,
    /// How the nodes are stored, and so how a parent names its children
    /// (BTREE_PHYSICAL, BTREE_EPHEMERAL, or neither for virtual, page 130).
    pub storage: Storage,
    /// The subtype of every node (page 41).
    pub subtype: u32,
    /// `bt_key_size` and `bt_val_size` of a tree of fixed sizes; `None`
    /// for variable sizes (page 126).
    pub fixed: Option<(usize, usize)>,
    /// The transaction of every node.
    pub xid: u64,
    /// A hashed tree without headers, the file-system tree of a sealed
    /// volume; `None` for every other tree.
    pub hashed: Option<Hashed>,
}

/// What a hashed tree without headers needs before it is built.
#[derive(Clone, Copy, Debug)]
pub struct Hashed {
    /// The identifier of the root node, which the caller reserved: a
    /// parent names a child by the child's identifier less this one (O21),
    /// so every identifier that `place` gives must lie above it.
    pub root_oid: u64,
    /// The hash of the volume's integrity metadata (page 152).
    pub hash: HashType,
}

/// A node as written: its identifier, its block, its bytes with their
/// checksum.
#[derive(Clone, Debug)]
pub struct WrittenNode {
    pub oid: u64,
    pub addr: u64,
    pub bytes: Vec<u8>,
}

/// A written tree.
#[derive(Clone, Debug)]
pub struct Tree {
    pub root_oid: u64,
    pub root_addr: u64,
    /// The root's level: zero for a tree of one node.
    pub root_level: u16,
    /// Every node, the root last.
    pub nodes: Vec<WrittenNode>,
}

/// Where a node goes: an identifier and a block. For a physical tree the
/// two are the same (page 12). For the root of a hashed tree the
/// identifier is [`Hashed::root_oid`], and `place` gives its block only.
pub type Place<'a> = dyn FnMut() -> Result<(u64, u64), String> + 'a;

/// The storage flags of a node's `o_type` (page 20).
fn storage_flag(s: Storage) -> u32 {
    match s {
        Storage::Virtual => 0,
        Storage::Ephemeral => OBJ_EPHEMERAL,
        Storage::Physical => OBJ_PHYSICAL,
    }
}

/// The bytes a record's key and value take in a node, each padded to
/// eight bytes.
fn kv_cost(key: &[u8], value: &[u8]) -> usize {
    key.len().next_multiple_of(8) + value.len().next_multiple_of(8)
}

/// `BTREE_TOC_ENTRY_INCREMENT` (page 131): the entries the table of
/// contents grows and shrinks by.
pub const TOC_ENTRY_INCREMENT: usize = 8;
/// `BTREE_NODE_MIN_ENTRY_COUNT` (page 133).
pub const NODE_MIN_ENTRY_COUNT: usize = 4;

/// `btree_key_max_size` of page 134: the longest key of a tree whose
/// nodes are `node_size` bytes.
pub fn key_max_size(node_size: usize) -> usize {
    let dataspace = node_size - DATA_START - INFO_LEN;
    let kvspace = dataspace - TOC_ENTRY_INCREMENT * 8;
    kvspace / NODE_MIN_ENTRY_COUNT - 8
}

/// How the writer lays a tree's nodes out (the module's text).
#[derive(Clone, Copy, Debug)]
enum Slack {
    /// The hashed tree of a sealed volume: a table of exactly the node's
    /// entries, the node as full as it gets.
    Packed,
    /// A tree of variable sizes: the table in increments, and `reserve`
    /// bytes kept free.
    Variable { reserve: usize },
    /// A tree of fixed sizes: a table of `slots` entries in every node,
    /// which holds `fill` of them at most.
    Fixed { slots: usize, fill: usize },
}

impl Slack {
    fn of(spec: &TreeSpec, level: u16) -> Slack {
        match (spec.hashed, spec.fixed) {
            (Some(_), _) => Slack::Packed,
            (None, None) => Slack::Variable {
                reserve: TOC_ENTRY_INCREMENT * 8 + key_max_size(spec.node_size) + 8,
            },
            (None, Some((k, v))) => {
                // Every entry a node can hold (mkapfs `min_table_size`,
                // which does not count the root's `btree_info_t`), and
                // those that fit a root beside that table. A nonleaf
                // node's value is an identifier.
                let v = if level == 0 { v } else { 8 };
                let entry = k.next_multiple_of(8) + v.next_multiple_of(8);
                let slots = (spec.node_size - DATA_START) / (entry + 4);
                let fit = (spec.node_size - DATA_START - INFO_LEN - slots * 4) / entry;
                Slack::Fixed {
                    slots,
                    fill: (fit.min(slots) * 3 / 4).max(1),
                }
            }
        }
    }

    /// The bytes of the table of contents of a node of `n` entries, each
    /// of `toc_entry` bytes.
    fn table(self, n: usize, toc_entry: usize) -> usize {
        match self {
            Slack::Packed => n * toc_entry,
            Slack::Variable { .. } => n.max(1).next_multiple_of(TOC_ENTRY_INCREMENT) * toc_entry,
            Slack::Fixed { slots, .. } => slots.max(n) * toc_entry,
        }
    }

    /// Whether a node with a storage area of `area` bytes takes `n`
    /// entries whose keys and values are `kv` bytes. One entry is taken
    /// whenever it fits the area at all.
    fn takes(self, area: usize, n: usize, kv: usize, toc_entry: usize) -> bool {
        let used = self.table(n, toc_entry) + kv;
        if used > area {
            return false;
        }
        match self {
            Slack::Packed => true,
            Slack::Variable { reserve } => n <= 1 || used + reserve <= area,
            Slack::Fixed { fill, .. } => n <= fill,
        }
    }
}

/// Write the tree of `records`, which the caller gives in the tree's key
/// order. `place` gives each node its identifier and block, the leaves
/// first and the root last.
pub fn write(
    spec: &TreeSpec,
    records: &[(Vec<u8>, Vec<u8>)],
    place: &mut Place<'_>,
) -> Result<Tree, String> {
    let toc_entry = if spec.fixed.is_some() { 4 } else { 8 };
    let storage_area = spec
        .node_size
        .checked_sub(DATA_START + INFO_LEN)
        .filter(|_| spec.node_size <= usize::from(u16::MAX) + 1)
        .ok_or_else(|| format!("a node of {} bytes", spec.node_size))?;
    let root_area = storage_area;
    let node_area = storage_area + INFO_LEN;
    if let Some((k, v)) = spec.fixed
        && let Some((i, _)) = records
            .iter()
            .enumerate()
            .find(|(_, (key, value))| key.len() != k || value.len() != v)
    {
        return Err(format!(
            "record {i} is not of the tree's fixed sizes, {k} and {v} bytes"
        ));
    }
    let (longest_key, longest_val) = records.iter().fold((0, 0), |(k, v), (key, value)| {
        (k.max(key.len()), v.max(value.len()))
    });

    let mut nodes: Vec<WrittenNode> = Vec::new();
    let mut level: u16 = 0;
    let mut items: Vec<(Vec<u8>, Vec<u8>)> = records.to_vec();
    loop {
        let slack = Slack::of(spec, level);
        let total: usize = items.iter().map(|(k, v)| kv_cost(k, v)).sum();
        if items.is_empty() || slack.takes(root_area, items.len(), total, toc_entry) {
            let (oid, addr) = place()?;
            let oid = spec.hashed.map_or(oid, |h| h.root_oid);
            let table = slack.table(items.len(), toc_entry);
            let mut bytes = node_bytes(spec, level, true, &items, table);
            let at = spec.node_size - INFO_LEN;
            let mut flags = match spec.storage {
                Storage::Physical => BTREE_PHYSICAL,
                Storage::Ephemeral => BTREE_EPHEMERAL,
                Storage::Virtual => 0,
            };
            if spec.hashed.is_some() {
                flags |= BTREE_HASHED | BTREE_NOHEADER;
            }
            let (key_size, val_size) = spec.fixed.unwrap_or((0, 0));
            put32(&mut bytes, at, flags);
            put32(&mut bytes, at + 4, spec.node_size as u32);
            put32(&mut bytes, at + 8, key_size as u32);
            put32(&mut bytes, at + 12, val_size as u32);
            put32(&mut bytes, at + 16, longest_key as u32);
            put32(&mut bytes, at + 20, longest_val as u32);
            put64(&mut bytes, at + 24, records.len() as u64);
            put64(&mut bytes, at + 32, nodes.len() as u64 + 1);
            seal(spec, &mut bytes, oid, OBJECT_TYPE_BTREE);
            nodes.push(WrittenNode { oid, addr, bytes });
            return Ok(Tree {
                root_oid: oid,
                root_addr: addr,
                root_level: level,
                nodes,
            });
        }
        if level == MAX_LEVEL {
            return Err(format!("a tree deeper than {MAX_LEVEL} levels"));
        }
        // Pack this level into nodes that are not the root.
        let mut groups: Vec<std::ops::Range<usize>> = Vec::new();
        let mut start = 0;
        let mut used = 0;
        for (i, (k, v)) in items.iter().enumerate() {
            let c = kv_cost(k, v);
            if !slack.takes(node_area, 1, c, toc_entry) {
                return Err(format!(
                    "a record of a {}-byte key and a {}-byte value does not fit a node of {} bytes",
                    k.len(),
                    v.len(),
                    spec.node_size
                ));
            }
            if !slack.takes(node_area, i - start + 1, used + c, toc_entry) {
                groups.push(start..i);
                start = i;
                used = 0;
            }
            used += c;
        }
        groups.push(start..items.len());
        let mut parents = Vec::with_capacity(groups.len());
        for g in groups {
            let (oid, addr) = place()?;
            let table = slack.table(g.len(), toc_entry);
            let mut bytes = node_bytes(spec, level, false, &items[g.clone()], table);
            seal(spec, &mut bytes, oid, OBJECT_TYPE_BTREE_NODE);
            let value = match spec.hashed {
                None => oid.to_le_bytes().to_vec(),
                Some(h) => {
                    let offset =
                        oid.checked_sub(h.root_oid)
                            .filter(|o| *o > 0)
                            .ok_or_else(|| {
                                format!(
                                    "node {oid} of a hashed tree does not lie above its root, {}",
                                    h.root_oid
                                )
                            })?;
                    let mut v = offset.to_le_bytes().to_vec();
                    v.extend(h.hash.digest(&bytes));
                    v
                }
            };
            nodes.push(WrittenNode { oid, addr, bytes });
            parents.push((items[g.start].0.clone(), value));
        }
        items = parents;
        level += 1;
    }
}

/// A node's bytes without its header: the node fields, the table of
/// contents in `toc_len` bytes, the keys and the values.
fn node_bytes(
    spec: &TreeSpec,
    level: u16,
    root: bool,
    items: &[(Vec<u8>, Vec<u8>)],
    toc_len: usize,
) -> Vec<u8> {
    let mut b = vec![0u8; spec.node_size];
    let fixed = spec.fixed.is_some();
    let toc_entry = if fixed { 4 } else { 8 };
    let key_start = DATA_START + toc_len;
    let value_end = if root {
        spec.node_size - INFO_LEN
    } else {
        spec.node_size
    };
    let mut kcur = 0usize;
    let mut vcur = value_end;
    for (i, (k, v)) in items.iter().enumerate() {
        let koff = kcur;
        b[key_start + koff..key_start + koff + k.len()].copy_from_slice(k);
        kcur += k.len().next_multiple_of(8);
        vcur -= v.len().next_multiple_of(8);
        b[vcur..vcur + v.len()].copy_from_slice(v);
        let voff = value_end - vcur;
        let at = DATA_START + i * toc_entry;
        put16(&mut b, at, koff as u16);
        if fixed {
            put16(&mut b, at + 2, voff as u16);
        } else {
            put16(&mut b, at + 2, k.len() as u16);
            put16(&mut b, at + 4, voff as u16);
            put16(&mut b, at + 6, v.len() as u16);
        }
    }
    let mut flags = 0;
    if root {
        flags |= BTNODE_ROOT;
    }
    if level == 0 {
        flags |= BTNODE_LEAF;
    }
    if fixed {
        flags |= BTNODE_FIXED_KV_SIZE;
    }
    if spec.hashed.is_some() {
        flags |= BTNODE_HASHED | BTNODE_NOHEADER;
    }
    put16(&mut b, 32, flags);
    put16(&mut b, 34, level);
    put32(&mut b, 36, items.len() as u32);
    // btn_table_space, btn_free_space, btn_key_free_list, btn_val_free_list.
    put16(&mut b, 40, 0);
    put16(&mut b, 42, toc_len as u16);
    put16(&mut b, 44, kcur as u16);
    put16(&mut b, 46, (vcur - key_start - kcur) as u16);
    put16(&mut b, 48, BTOFF_INVALID);
    put16(&mut b, 50, 0);
    put16(&mut b, 52, BTOFF_INVALID);
    put16(&mut b, 54, 0);
    b
}

/// The node's header and checksum; a node without a header keeps the 32
/// zero bytes there (page 131).
fn seal(spec: &TreeSpec, b: &mut [u8], oid: u64, kind: u32) {
    if spec.hashed.is_some() {
        return;
    }
    put64(b, 8, oid);
    put64(b, 16, spec.xid);
    put32(b, 24, storage_flag(spec.storage) | kind);
    put32(b, 28, spec.subtype);
    object::seal_checksum(b);
}
