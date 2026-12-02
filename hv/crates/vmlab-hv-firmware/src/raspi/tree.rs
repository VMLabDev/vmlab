//! A flattened device tree as a tree of nodes that the firmware stage edits
//! and writes back (phase raspi, RF5 and RF6).
//!
//! Sources read: the Devicetree Specification 0.4, chapter 5 (the header,
//! the memory reservation block, the structure block and the strings block)
//! and chapter 3 (`/aliases`, `/chosen`, `/memory`, `status`).

use super::Error;

const MAGIC: u32 = 0xd00d_feed;
const BEGIN_NODE: u32 = 1;
const END_NODE: u32 = 2;
const PROP: u32 = 3;
const NOP: u32 = 4;
const END: u32 = 9;
/// How deep nodes nest. A tree comes from the SD card, which the guest can
/// write before a reset, and every walk of the tree, its writer and its
/// drop recurse once per level: a blob of nothing but empty `BEGIN_NODE`
/// tokens would overflow the stack. The trees of a Pi nest fewer than ten
/// levels, an overlay's a few more under its `fragment@n/__overlay__`.
pub const MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Node {
    pub name: String,
    pub properties: Vec<(String, Vec<u8>)>,
    pub children: Vec<Node>,
}

/// A whole tree: its memory reservations and its root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tree {
    pub reservations: Vec<(u64, u64)>,
    pub root: Node,
    pub boot_cpu: u32,
}

fn be32(bytes: &[u8], at: usize) -> Result<u32, Error> {
    bytes
        .get(at..at.checked_add(4).ok_or_else(past)?)
        .map(|b| u32::from_be_bytes(b.try_into().unwrap()))
        .ok_or_else(|| Error::Tree("the tree ends inside a field".into()))
}

fn past() -> Error {
    Error::Tree("an offset is past the end of the tree".into())
}

/// `a + b` for offsets into the blob, refused on an overflow.
fn add(a: usize, b: usize) -> Result<usize, Error> {
    a.checked_add(b).ok_or_else(past)
}

/// The offset after a field of `len` bytes at `at`, on a 4-byte boundary.
fn aligned_end(at: usize, len: usize) -> Result<usize, Error> {
    add(at, len)?.checked_next_multiple_of(4).ok_or_else(past)
}

fn c_string(bytes: &[u8], at: usize) -> Result<&str, Error> {
    let rest = bytes
        .get(at..)
        .ok_or_else(|| Error::Tree("a name is past the end of its block".into()))?;
    let end = rest
        .iter()
        .position(|b| *b == 0)
        .ok_or_else(|| Error::Tree("a name has no end".into()))?;
    std::str::from_utf8(&rest[..end]).map_err(|_| Error::Tree("a name is not UTF-8".into()))
}

impl Node {
    pub fn property(&self, name: &str) -> Option<&[u8]> {
        self.properties
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_slice())
    }

    pub fn string(&self, name: &str) -> Option<&str> {
        let value = self.property(name)?;
        std::str::from_utf8(value.strip_suffix(&[0]).unwrap_or(value)).ok()
    }

    /// The first string of `compatible`, and each one after it.
    pub fn compatible(&self) -> impl Iterator<Item = &str> {
        self.property("compatible")
            .unwrap_or_default()
            .split(|b| *b == 0)
            .filter(|s| !s.is_empty())
            .filter_map(|s| std::str::from_utf8(s).ok())
    }

    pub fn set(&mut self, name: &str, value: Vec<u8>) {
        match self.properties.iter_mut().find(|(n, _)| n == name) {
            Some((_, v)) => *v = value,
            None => self.properties.push((name.to_string(), value)),
        }
    }

    pub fn set_string(&mut self, name: &str, value: &str) {
        let mut bytes = value.as_bytes().to_vec();
        bytes.push(0);
        self.set(name, bytes);
    }

    pub fn set_cells(&mut self, name: &str, cells: &[u32]) {
        self.set(name, cells.iter().flat_map(|c| c.to_be_bytes()).collect());
    }

    pub fn remove(&mut self, name: &str) {
        self.properties.retain(|(n, _)| n != name);
    }

    pub fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.name == name)
    }

    pub fn child_mut(&mut self, name: &str) -> Option<&mut Node> {
        self.children.iter_mut().find(|c| c.name == name)
    }

    /// The child `name`, made when it is absent.
    pub fn child_or_new(&mut self, name: &str) -> &mut Node {
        if let Some(index) = self.children.iter().position(|c| c.name == name) {
            return &mut self.children[index];
        }
        self.children.push(Node {
            name: name.to_string(),
            ..Node::default()
        });
        self.children.last_mut().unwrap()
    }

    fn cells(&self, name: &str, default: u32) -> u32 {
        self.property(name)
            .and_then(|v| v.get(..4))
            .map(|v| u32::from_be_bytes(v.try_into().unwrap()))
            .unwrap_or(default)
    }

    /// `#address-cells` and `#size-cells` of this node, for its children.
    pub fn address_cells(&self) -> (u32, u32) {
        (
            self.cells("#address-cells", 2),
            self.cells("#size-cells", 1),
        )
    }

    /// The levels of nodes from this one down, 1 for a node with no child.
    pub fn depth(&self) -> usize {
        1 + self.children.iter().map(Node::depth).max().unwrap_or(0)
    }

    /// Visit this node and each node below it with its path.
    pub fn walk(&self, path: &str, visit: &mut dyn FnMut(&str, &Node)) {
        visit(if path.is_empty() { "/" } else { path }, self);
        for child in &self.children {
            child.walk(&format!("{path}/{}", child.name), visit);
        }
    }

    fn write(&self, out: &mut Writer) {
        out.word(BEGIN_NODE);
        out.structure.extend_from_slice(self.name.as_bytes());
        out.structure.push(0);
        out.pad();
        for (name, value) in &self.properties {
            out.word(PROP);
            out.word(value.len() as u32);
            let offset = out.name(name);
            out.word(offset);
            out.structure.extend_from_slice(value);
            out.pad();
        }
        for child in &self.children {
            child.write(out);
        }
        out.word(END_NODE);
    }
}

#[derive(Default)]
struct Writer {
    structure: Vec<u8>,
    strings: Vec<u8>,
    names: std::collections::BTreeMap<String, u32>,
}

impl Writer {
    fn word(&mut self, value: u32) {
        self.structure.extend_from_slice(&value.to_be_bytes());
    }

    fn pad(&mut self) {
        while !self.structure.len().is_multiple_of(4) {
            self.structure.push(0);
        }
    }

    fn name(&mut self, name: &str) -> u32 {
        if let Some(offset) = self.names.get(name) {
            return *offset;
        }
        let offset = self.strings.len() as u32;
        self.strings.extend_from_slice(name.as_bytes());
        self.strings.push(0);
        self.names.insert(name.to_string(), offset);
        offset
    }
}

impl Tree {
    /// Read a flattened device tree of version 16 or 17.
    pub fn parse(blob: &[u8]) -> Result<Self, Error> {
        if be32(blob, 0)? != MAGIC {
            return Err(Error::Tree("no flattened device tree magic".into()));
        }
        let total = be32(blob, 4)? as usize;
        let blob = blob
            .get(..total)
            .ok_or_else(|| Error::Tree("the tree is shorter than its header says".into()))?;
        let structure_at = be32(blob, 8)? as usize;
        let strings_at = be32(blob, 12)? as usize;
        let reservations_at = be32(blob, 16)? as usize;
        let version = be32(blob, 20)?;
        let boot_cpu = be32(blob, 28)?;
        if version < 16 {
            return Err(Error::Tree(format!(
                "tree version {version} is older than 16"
            )));
        }
        let strings = blob
            .get(strings_at..)
            .ok_or_else(|| Error::Tree("the strings block is past the end".into()))?;
        let mut reservations = Vec::new();
        let mut at = reservations_at;
        loop {
            let field = |at| -> Result<u64, Error> {
                Ok((u64::from(be32(blob, at)?) << 32) | u64::from(be32(blob, add(at, 4)?)?))
            };
            let (address, size) = (field(at)?, field(add(at, 8)?)?);
            if address == 0 && size == 0 {
                break;
            }
            reservations.push((address, size));
            at = add(at, 16)?;
        }
        let mut at = structure_at;
        let mut stack: Vec<Node> = Vec::new();
        let mut root = None;
        loop {
            let token = be32(blob, at)?;
            at = add(at, 4)?;
            match token {
                BEGIN_NODE => {
                    if stack.len() >= MAX_DEPTH {
                        return Err(Error::Tree(format!(
                            "the nodes nest deeper than {MAX_DEPTH} levels"
                        )));
                    }
                    let name = c_string(blob, at)?.to_string();
                    at = aligned_end(at, add(name.len(), 1)?)?;
                    stack.push(Node {
                        name,
                        ..Node::default()
                    });
                }
                END_NODE => {
                    let node = stack
                        .pop()
                        .ok_or_else(|| Error::Tree("an end of node with no node".into()))?;
                    match stack.last_mut() {
                        Some(parent) => parent.children.push(node),
                        None => root = Some(node),
                    }
                }
                PROP => {
                    let len = be32(blob, at)? as usize;
                    let name = c_string(strings, be32(blob, add(at, 4)?)? as usize)?.to_string();
                    let start = add(at, 8)?;
                    let value = blob
                        .get(start..add(start, len)?)
                        .ok_or_else(|| Error::Tree(format!("property {name} is past the end")))?
                        .to_vec();
                    at = aligned_end(start, len)?;
                    stack
                        .last_mut()
                        .ok_or_else(|| Error::Tree("a property outside a node".into()))?
                        .properties
                        .push((name, value));
                }
                NOP => {}
                END => break,
                other => return Err(Error::Tree(format!("unknown token {other}"))),
            }
        }
        let root = root.ok_or_else(|| Error::Tree("the tree has no root".into()))?;
        Ok(Self {
            reservations,
            root,
            boot_cpu,
        })
    }

    /// Write the tree as version 17.
    pub fn to_blob(&self) -> Vec<u8> {
        let mut writer = Writer::default();
        self.root.write(&mut writer);
        writer.word(END);
        let mut reservations = Vec::new();
        for (address, size) in self.reservations.iter().chain([&(0, 0)]) {
            reservations.extend_from_slice(&address.to_be_bytes());
            reservations.extend_from_slice(&size.to_be_bytes());
        }
        let header = 40;
        let reservations_at = header;
        let structure_at = reservations_at + reservations.len();
        let strings_at = structure_at + writer.structure.len();
        let total = strings_at + writer.strings.len();
        let mut blob = Vec::with_capacity(total);
        for word in [
            MAGIC,
            total as u32,
            structure_at as u32,
            strings_at as u32,
            reservations_at as u32,
            17,
            16,
            self.boot_cpu,
            writer.strings.len() as u32,
            writer.structure.len() as u32,
        ] {
            blob.extend_from_slice(&word.to_be_bytes());
        }
        blob.extend(reservations);
        blob.extend(writer.structure);
        blob.extend(writer.strings);
        blob
    }

    /// The node at an absolute path, or at an alias.
    pub fn node(&self, path: &str) -> Option<&Node> {
        let path = self.resolve(path)?;
        let mut node = &self.root;
        for part in path.split('/').filter(|p| !p.is_empty()) {
            node = node.child(part)?;
        }
        Some(node)
    }

    pub fn node_mut(&mut self, path: &str) -> Option<&mut Node> {
        let path = self.resolve(path)?;
        let mut node = &mut self.root;
        for part in path.split('/').filter(|p| !p.is_empty()) {
            node = node.child_mut(part)?;
        }
        Some(node)
    }

    /// An absolute path, from a path or from the name of an alias.
    pub fn resolve(&self, path: &str) -> Option<String> {
        if path.starts_with('/') {
            return Some(path.to_string());
        }
        self.alias(path)
    }

    pub fn alias(&self, name: &str) -> Option<String> {
        self.root.child("aliases")?.string(name).map(str::to_string)
    }

    /// Remove the node at `path`. `true` when it was there.
    pub fn remove(&mut self, path: &str) -> bool {
        let Some((parent, name)) = path.rsplit_once('/') else {
            return false;
        };
        let parent = if parent.is_empty() { "/" } else { parent };
        let Some(parent) = self.node_mut(parent) else {
            return false;
        };
        let before = parent.children.len();
        parent.children.retain(|c| c.name != name);
        parent.children.len() != before
    }

    /// The paths of every node, in tree order.
    pub fn paths(&self, keep: impl Fn(&Node) -> bool) -> Vec<String> {
        let mut out = Vec::new();
        self.root.walk("", &mut |path, node| {
            if keep(node) {
                out.push(path.to_string());
            }
        });
        out
    }
}
