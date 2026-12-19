//! The B-tree writer (AW4; the reference, pages 122 to 134): a tree of one
//! or several levels from sorted records, with fixed or variable keys and
//! values, and the `btree_info_t` at the end of its root.
//!
//! The tree is built from the leaves up. The records are packed into
//! leaves in their order, each leaf as full as its storage area allows;
//! the first key of each node and its identifier become a record of the
//! level above, until one node holds them all and becomes the root. A
//! root keeps `btree_info_t` in its last bytes (page 126), so it holds
//! less than another node.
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

/// The bytes an entry takes in a node: its table entry, its key and its
/// value, each of the last two padded to eight bytes.
fn cost(toc_entry: usize, key: &[u8], value: &[u8]) -> usize {
    toc_entry + key.len().next_multiple_of(8) + value.len().next_multiple_of(8)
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
        let total: usize = items.iter().map(|(k, v)| cost(toc_entry, k, v)).sum();
        if total <= root_area {
            let (oid, addr) = place()?;
            let oid = spec.hashed.map_or(oid, |h| h.root_oid);
            let mut bytes = node_bytes(spec, level, true, &items);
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
            let c = cost(toc_entry, k, v);
            if c > node_area {
                return Err(format!(
                    "a record of a {}-byte key and a {}-byte value does not fit a node of {} bytes",
                    k.len(),
                    v.len(),
                    spec.node_size
                ));
            }
            if used + c > node_area {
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
            let mut bytes = node_bytes(spec, level, false, &items[g.clone()]);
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
/// contents, the keys and the values.
fn node_bytes(spec: &TreeSpec, level: u16, root: bool, items: &[(Vec<u8>, Vec<u8>)]) -> Vec<u8> {
    let mut b = vec![0u8; spec.node_size];
    let fixed = spec.fixed.is_some();
    let toc_entry = if fixed { 4 } else { 8 };
    let toc_len = items.len() * toc_entry;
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
