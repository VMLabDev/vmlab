//! The device tree in Apple's binary format, the ADT (phase asahi V1, V2):
//! a builder that writes one and a reader that reads one back, for the
//! tests that compare what the builder wrote with the table it was given.
//!
//! The format, as m1n1 v1.9.9 walks it (W2, `rust/src/adt.rs`): a node is
//! its count of properties (at least one) and its count of children, two
//! little-endian 32-bit words, then its properties, then its children. A
//! property is a name of 32 bytes ending in NUL, a size of 32 bits, and the
//! value padded with zeros to a multiple of 4. A value has no type. The
//! name of a node is its property `name`. m1n1 refuses a size with any of
//! bits 20 to 30 set, more than 2048 properties or children, and a depth
//! past 8. Bit 31 of a size is the template flag: the loader fills the
//! property (phase macos-m1, M9).
//!
//! The reader of a foreign tree (phase macos-m1, V1, card MC4) reads the
//! user's tree file of the J274 with the same limits ([`decode_foreign`]),
//! keeps the template flag of each property apart, and takes zeros after
//! the tree. Nothing of a user's tree is in the repo: the tests write
//! made-up trees with the flag ([`encode_foreign`], F1).

/// The longest property name: 31 bytes and the NUL.
pub const NAME_LEN: usize = 32;
/// The largest value that m1n1 reads: below 1 MiB.
pub const MAX_VALUE: usize = (1 << 20) - 1;
/// The most properties and children of a node that m1n1 reads.
pub const MAX_COUNT: usize = 2048;
/// The deepest path that m1n1 follows.
pub const MAX_DEPTH: usize = 8;

/// A node of the tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    /// The properties in order. The first is `name`.
    pub properties: Vec<(String, Vec<u8>)>,
    pub children: Vec<Node>,
}

impl Node {
    /// A node with its `name` property.
    pub fn new(name: &str) -> Self {
        Self {
            properties: vec![("name".into(), cstring(name))],
            children: Vec::new(),
        }
    }

    /// The node's name, from its `name` property.
    pub fn name(&self) -> Option<&str> {
        let value = self.property("name")?;
        std::str::from_utf8(value.split(|byte| *byte == 0).next()?).ok()
    }

    /// The value of a property.
    pub fn property(&self, name: &str) -> Option<&[u8]> {
        self.properties
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_slice())
    }

    /// The child of that name.
    pub fn child(&self, name: &str) -> Option<&Node> {
        self.children
            .iter()
            .find(|child| child.name() == Some(name))
    }

    /// The node at a path of names from this one, `/` between them.
    pub fn at(&self, path: &str) -> Option<&Node> {
        path.split('/')
            .filter(|part| !part.is_empty())
            .try_fold(self, |node, part| node.child(part))
    }

    /// The node at a path of names from this one, to change it.
    pub fn at_mut(&mut self, path: &str) -> Option<&mut Node> {
        path.split('/')
            .filter(|part| !part.is_empty())
            .try_fold(self, |node, part| {
                node.children
                    .iter_mut()
                    .find(|child| child.name() == Some(part))
            })
    }

    /// Set a property to `value`, in its place when the node has it, else
    /// after the others.
    pub fn set(&mut self, name: &str, value: Vec<u8>) {
        match self.properties.iter_mut().find(|(key, _)| key == name) {
            Some((_, slot)) => *slot = value,
            None => self.properties.push((name.into(), value)),
        }
    }

    /// Add a property with raw bytes.
    pub fn bytes(mut self, name: &str, value: &[u8]) -> Self {
        self.properties.push((name.into(), value.to_vec()));
        self
    }

    /// Add a 32-bit property.
    pub fn u32(self, name: &str, value: u32) -> Self {
        self.bytes(name, &value.to_le_bytes())
    }

    /// Add a 64-bit property.
    pub fn u64(self, name: &str, value: u64) -> Self {
        self.bytes(name, &value.to_le_bytes())
    }

    /// Add a string property, with its NUL.
    pub fn string(self, name: &str, value: &str) -> Self {
        self.bytes(name, &cstring(value))
    }

    /// Add a property of 32-bit cells: an address or a size of two cells
    /// is low word first, as m1n1 reads `reg` and `ranges`.
    pub fn cells(self, name: &str, cells: &[u32]) -> Self {
        let value: Vec<u8> = cells.iter().flat_map(|cell| cell.to_le_bytes()).collect();
        self.bytes(name, &value)
    }

    /// Add a child.
    pub fn with(mut self, child: Node) -> Self {
        self.children.push(child);
        self
    }
}

fn cstring(value: &str) -> Vec<u8> {
    let mut bytes = value.as_bytes().to_vec();
    bytes.push(0);
    bytes
}

/// A 64-bit address or size as two cells, low word first.
pub fn cells64(value: u64) -> [u32; 2] {
    [value as u32, (value >> 32) as u32]
}

/// Write the tree. Fails on what m1n1 would refuse to read.
pub fn encode(root: &Node) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    encode_node(root, 1, "", &[], &mut out)?;
    Ok(out)
}

/// Write a tree with the template flag on the properties that `tree`
/// names: a made-up tree in the form of a user's tree file, for tests
/// (F1).
pub fn encode_foreign(tree: &Foreign) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    encode_node(&tree.root, 1, "", &tree.templates, &mut out)?;
    Ok(out)
}

fn encode_node(
    node: &Node,
    depth: usize,
    parent: &str,
    templates: &[(String, String)],
    out: &mut Vec<u8>,
) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err(format!("the ADT is deeper than {MAX_DEPTH}"));
    }
    let name = node.name().unwrap_or("?");
    if node.properties.is_empty() || node.properties.len() > MAX_COUNT {
        return Err(format!(
            "ADT node {name}: 1 to {MAX_COUNT} properties, not {}",
            node.properties.len()
        ));
    }
    if node.children.len() > MAX_COUNT {
        return Err(format!("ADT node {name}: more than {MAX_COUNT} children"));
    }
    let path = child_path(parent, name, depth);
    out.extend((node.properties.len() as u32).to_le_bytes());
    out.extend((node.children.len() as u32).to_le_bytes());
    for (key, value) in &node.properties {
        if key.is_empty() || key.len() >= NAME_LEN || key.contains('\0') {
            return Err(format!(
                "ADT node {name}: the property name {key:?} is not 1 to 31 bytes"
            ));
        }
        if value.len() > MAX_VALUE {
            return Err(format!(
                "ADT node {name}: the property {key} is larger than {MAX_VALUE} bytes"
            ));
        }
        let mut field = [0u8; NAME_LEN];
        field[..key.len()].copy_from_slice(key.as_bytes());
        out.extend(field);
        let flag = if templates
            .iter()
            .any(|(at, flagged)| *at == path && flagged == key)
        {
            TEMPLATE
        } else {
            0
        };
        out.extend((value.len() as u32 | flag).to_le_bytes());
        out.extend(value);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    for child in &node.children {
        encode_node(child, depth + 1, &path, templates, out)?;
    }
    Ok(())
}

/// Read a tree, with the limits of m1n1's reader. The whole buffer must be
/// the tree.
pub fn decode(bytes: &[u8]) -> Result<Node, String> {
    let mut at = 0;
    let node = decode_node(bytes, &mut at, 1, "", &mut Vec::new())?;
    if at != bytes.len() {
        return Err(format!(
            "the ADT ends at {at:#x}, before the end of the buffer at {:#x}",
            bytes.len()
        ));
    }
    Ok(node)
}

/// A tree that vmlab-hv did not write: the user's tree file of the J274
/// (phase macos-m1, V1, card MC4), with the properties whose size has the
/// template flag (M9), the ones the loader fills.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Foreign {
    pub root: Node,
    /// Each property with the template flag: the path of its node from the
    /// root, `/` before each name (the root is `/`), and its name.
    pub templates: Vec<(String, String)>,
}

impl Foreign {
    /// Whether `property` of the node at `path` has the template flag.
    pub fn is_template(&self, path: &str, property: &str) -> bool {
        self.templates
            .iter()
            .any(|(node, name)| node == path && name == property)
    }
}

/// The template flag of a property's size (M9): bit 31, which m1n1's
/// reader keeps apart as `is_template`.
pub const TEMPLATE: u32 = 1 << 31;

/// Read a tree from outside vmlab-hv, with the limits of [`decode`]. The
/// tree may be followed by zeros, as a file or a payload padded to a block
/// may be; any other byte after it is refused.
pub fn decode_foreign(bytes: &[u8]) -> Result<Foreign, String> {
    let mut at = 0;
    let mut templates = Vec::new();
    let root = decode_node(bytes, &mut at, 1, "", &mut templates)?;
    if bytes[at..].iter().any(|byte| *byte != 0) {
        return Err(format!(
            "the ADT ends at {at:#x}, and the buffer has more than zeros after it, to {:#x}",
            bytes.len()
        ));
    }
    Ok(Foreign { root, templates })
}

/// The path of a node from the root: `/` for the root, `/arm-io/uart0`
/// for a node below it.
fn child_path(parent: &str, name: &str, depth: usize) -> String {
    match depth {
        1 => "/".into(),
        2 => format!("/{name}"),
        _ => format!("{parent}/{name}"),
    }
}

fn word(bytes: &[u8], at: &mut usize) -> Result<u32, String> {
    let value = bytes
        .get(*at..*at + 4)
        .ok_or_else(|| format!("the ADT ends inside a word at {at:#x}"))?;
    *at += 4;
    Ok(u32::from_le_bytes(value.try_into().unwrap()))
}

fn decode_node(
    bytes: &[u8],
    at: &mut usize,
    depth: usize,
    parent: &str,
    templates: &mut Vec<(String, String)>,
) -> Result<Node, String> {
    if depth > MAX_DEPTH {
        return Err(format!("the ADT is deeper than {MAX_DEPTH}"));
    }
    let properties = word(bytes, at)? as usize;
    let children = word(bytes, at)? as usize;
    if properties == 0 || properties > MAX_COUNT || children > MAX_COUNT {
        return Err(format!(
            "an ADT node at {:#x} has {properties} properties and {children} children",
            *at - 8
        ));
    }
    let mut node = Node {
        properties: Vec::with_capacity(properties),
        children: Vec::with_capacity(children),
    };
    let mut flagged = Vec::new();
    for _ in 0..properties {
        let field = bytes
            .get(*at..*at + NAME_LEN)
            .ok_or("the ADT ends inside a property name")?;
        *at += NAME_LEN;
        let end = field
            .iter()
            .position(|byte| *byte == 0)
            .ok_or("an ADT property name has no NUL")?;
        let key = std::str::from_utf8(&field[..end])
            .map_err(|_| "an ADT property name is not UTF-8")?
            .to_string();
        let size = word(bytes, at)?;
        if size & 0x7ff0_0000 != 0 {
            return Err(format!("the ADT property {key} has the size {size:#x}"));
        }
        // The top bit is a flag of the real format, not a part of the size
        // (M9): the loader fills the property.
        let template = size & TEMPLATE != 0;
        let size = (size & !TEMPLATE) as usize;
        let value = bytes
            .get(*at..*at + size)
            .ok_or_else(|| format!("the ADT ends inside the property {key}"))?
            .to_vec();
        if *at + size.next_multiple_of(4) > bytes.len() {
            return Err(format!(
                "the ADT ends inside the padding of the property {key}"
            ));
        }
        *at += size.next_multiple_of(4);
        if template {
            flagged.push(key.clone());
        }
        node.properties.push((key, value));
    }
    let path = child_path(parent, node.name().unwrap_or("?"), depth);
    templates.extend(flagged.into_iter().map(|key| (path.clone(), key)));
    for _ in 0..children {
        node.children
            .push(decode_node(bytes, at, depth + 1, &path, templates)?);
    }
    Ok(node)
}

#[cfg(test)]
mod tests;
