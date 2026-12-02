//! `dtoverlay` and `dtparam` in the firmware stage (phase raspi, RF7): the
//! parameters of a tree (its `__overrides__`), the merge of an overlay into
//! the base tree, and the overlays that are never applied.
//!
//! Sources read: the public Raspberry Pi documentation "Device Trees,
//! overlays, and parameters" (the overlay format with `fragment@n`,
//! `target`, `target-path`, `__overlay__` and `__dormant__`; `__fixups__`,
//! `__local_fixups__` and `__symbols__`; the `__overrides__` declarations
//! and their forms; the order of `dtparam` lines after a `dtoverlay`),
//! *from memory* where a comment says so, and the Devicetree Specification
//! 0.4 (`phandle`, `/aliases`). No firmware or `dtoverlay` source was read.

use super::Log;
use super::config::parse_number;
use super::tree::{MAX_DEPTH, Node, Tree};

/// A line of `config.txt` that changes the tree, in the order of the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Directive {
    /// `dtoverlay=<name>[,<param>[=<value>]]...`. The `dtparam` lines after
    /// it are the overlay's. An empty name (`dtoverlay=`) ends them: the
    /// lines after it are the base tree's again (*from memory*).
    Overlay { name: String, params: Vec<Param> },
    /// `dtparam=<param>[=<value>][,...]`.
    Params(Vec<Param>),
}

/// One parameter: its name, and its value when the line gives one. A
/// parameter without a value is `on`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Param {
    pub name: String,
    pub value: Option<String>,
}

impl std::fmt::Display for Param {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.value {
            Some(value) => write!(f, "{}={value}", self.name),
            None => f.write_str(&self.name),
        }
    }
}

/// The parameters of a line, split at its commas.
pub fn parse_params(text: &str) -> Vec<Param> {
    text.split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| match p.split_once('=') {
            Some((name, value)) => Param {
                name: name.trim().to_string(),
                value: Some(value.trim().to_string()),
            },
            None => Param {
                name: p.to_string(),
                value: None,
            },
        })
        .collect()
}

/// The directive of a `dtoverlay` line.
pub fn parse_overlay(text: &str) -> Directive {
    let (name, rest) = text.split_once(',').unwrap_or((text, ""));
    Directive::Overlay {
        name: name.trim().to_string(),
        params: parse_params(rest),
    }
}

/// The overlays that turn on hardware the machine leaves out (RQ3: the
/// display is the firmware framebuffer through the mailbox; there is no
/// V3D, HVS, HDMI, DSI, DPI or camera interface). Each name here is a
/// prefix of the overlays it covers: `vc4-kms-v3d` covers
/// `vc4-kms-v3d-pi4`, `vc4-kms-` every KMS display overlay. The sensors
/// are what `camera_auto_detect` loads for a camera it finds (*from
/// memory* of the camera documentation).
pub const NEVER_APPLIED: &[(&str, &str)] = &[
    (
        "vc4-kms-v3d",
        "it turns on the V3D and the HVS, which the machine does not have (RQ3); the kernel \
         keeps the firmware framebuffer of the base tree",
    ),
    (
        "vc4-fkms-v3d",
        "it turns on the V3D and the firmware KMS, which the machine does not have (RQ3); the \
         kernel keeps the firmware framebuffer of the base tree",
    ),
    (
        "vc4-kms-",
        "it is a display on the HVS (DSI or DPI), which the machine does not have (RQ3)",
    ),
    (
        "imx",
        "it is a camera, and the machine has no camera interface (RQ3)",
    ),
    (
        "ov5647",
        "it is a camera, and the machine has no camera interface (RQ3)",
    ),
    (
        "ov7251",
        "it is a camera, and the machine has no camera interface (RQ3)",
    ),
    (
        "ov9281",
        "it is a camera, and the machine has no camera interface (RQ3)",
    ),
    (
        "ov64a40",
        "it is a camera, and the machine has no camera interface (RQ3)",
    ),
    (
        "irs1125",
        "it is a camera, and the machine has no camera interface (RQ3)",
    ),
];

/// Why the overlay `name` is never applied, or `None`.
pub fn never_applied(name: &str) -> Option<&'static str> {
    NEVER_APPLIED
        .iter()
        .find(|(prefix, _)| name.starts_with(prefix))
        .map(|(_, why)| *why)
}

/// The value of a parameter as a truth: no value is `on`.
fn truth(value: Option<&str>) -> Option<bool> {
    let Some(value) = value else {
        return Some(true);
    };
    match value.trim().to_ascii_lowercase().as_str() {
        "" | "on" | "true" | "yes" | "y" | "okay" => Some(true),
        "off" | "false" | "no" | "n" | "disabled" => Some(false),
        other => parse_number(other).map(|n| n != 0),
    }
}

/// The `phandle` of a node, or its older name `linux,phandle`.
fn phandle_of(node: &Node) -> Option<u32> {
    node.property("phandle")
        .or_else(|| node.property("linux,phandle"))
        .and_then(|v| v.get(..4))
        .map(|v| u32::from_be_bytes(v.try_into().unwrap()))
}

/// The path of the node whose phandle is `phandle`.
pub fn path_of_phandle(tree: &Tree, phandle: u32) -> Option<String> {
    let mut found = None;
    tree.root.walk("", &mut |path, node| {
        if found.is_none() && phandle_of(node) == Some(phandle) {
            found = Some(path.to_string());
        }
    });
    found
}

/// The largest phandle of the tree, 0 when it has none.
pub fn max_phandle(tree: &Tree) -> u32 {
    let mut max = 0;
    tree.root.walk("", &mut |_, node| {
        max = max.max(phandle_of(node).unwrap_or(0));
    });
    max
}

/// The NUL-separated strings of a property.
fn strings(value: &[u8]) -> Vec<String> {
    value
        .split(|b| *b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect()
}

/// How a write may change the length of a property.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Grow {
    /// The bytes must fall inside the property: a fixup fills a cell that
    /// dtc wrote.
    Inside,
    /// The bytes may also run past the end, when they start inside the
    /// property or right at its end: a parameter's cell may add one cell,
    /// never a gap.
    Append,
}

/// Write `bytes` into the property `name` of `node` at `offset`. The
/// offset comes from files on the SD card that the guest can write before
/// a reset, so it is checked: past what `grow` allows the write is refused
/// with an error, and no addition can overflow.
fn write_at(
    node: &mut Node,
    name: &str,
    offset: usize,
    bytes: &[u8],
    grow: Grow,
) -> Result<(), String> {
    let mut value = node.property(name).unwrap_or_default().to_vec();
    let end = offset
        .checked_add(bytes.len())
        .ok_or_else(|| format!("the offset {offset} of {name} is past any property"))?;
    let fits = match grow {
        Grow::Inside => end <= value.len(),
        Grow::Append => offset <= value.len(),
    };
    if !fits {
        return Err(format!(
            "the offset {offset} of {name} is past the end of the property, which has {} bytes",
            value.len()
        ));
    }
    if value.len() < end {
        value.resize(end, 0);
    }
    value[offset..end].copy_from_slice(bytes);
    node.set(name, value);
    Ok(())
}

/// Apply the parameter `name` of `tree`'s `/__overrides__` with `value`.
/// The result names each change, for the log.
///
/// An override is a list of entries, each a phandle and a string. The
/// string names a property of the node of the phandle and how the value
/// goes into it (*from memory* of the documentation):
///
/// - `prop`: a string; for `status` a truth becomes `okay` or `disabled`.
/// - `prop:n`, `prop;n`, `prop.n`, `prop#n`: a cell of 32, 16, 8 or 64
///   bits at byte offset `n`.
/// - `prop?`: a truth that makes the property empty or removes it, and
///   `prop!` the inverse.
/// - `prop[`: a byte string, written in hexadecimal.
/// - `<spec>=<literal>`: the literal instead of the parameter's value.
/// - `<spec>{key=value,...}`: the value of the table's entry for the
///   parameter's value (the `audio` parameter of the Pi 4 trees, *measured*
///   in `bcm2711-rpi-4-b.dtb`).
/// - A string for `bootargs` is added to its end.
///
/// A phandle of 0 controls the fragments of an overlay: `+n` enables
/// fragment `n` when the value is true, `-n` disables it when the value is
/// true, `=n` enables it when the value is true and disables it otherwise,
/// and `!n` the inverse of `=n`.
pub fn apply_param(
    tree: &mut Tree,
    name: &str,
    value: Option<&str>,
) -> Result<Vec<String>, String> {
    let entries = tree
        .node("/__overrides__")
        .and_then(|o| o.property(name))
        .ok_or_else(|| format!("the tree has no parameter {name}"))?
        .to_vec();
    let mut at = 0;
    let mut parsed = Vec::new();
    while at < entries.len() {
        let phandle = entries
            .get(at..at + 4)
            .map(|b| u32::from_be_bytes(b.try_into().unwrap()))
            .ok_or_else(|| format!("the parameter {name} ends inside a phandle"))?;
        at += 4;
        let rest = &entries[at..];
        let end = rest
            .iter()
            .position(|b| *b == 0)
            .ok_or_else(|| format!("the parameter {name} has a string with no end"))?;
        let spec = String::from_utf8_lossy(&rest[..end]).into_owned();
        at += end + 1;
        parsed.push((phandle, spec));
    }
    let mut changes = Vec::new();
    for (phandle, spec) in parsed {
        if phandle == 0 {
            changes.extend(fragments(tree, name, &spec, value)?);
            continue;
        }
        let path = path_of_phandle(tree, phandle).ok_or_else(|| {
            format!("the parameter {name} names phandle {phandle}, which no node has")
        })?;
        changes.push(property(tree, &path, name, &spec, value)?);
    }
    Ok(changes)
}

/// One entry of an override with a node: set the property of its spec.
fn property(
    tree: &mut Tree,
    path: &str,
    name: &str,
    spec: &str,
    value: Option<&str>,
) -> Result<String, String> {
    let looked_up;
    let (spec, value) = if let Some((spec, table)) = spec.split_once('{') {
        looked_up = lookup(table.trim_end_matches('}'), value)
            .ok_or_else(|| format!("the parameter {name} has no entry for {value:?}"))?;
        (spec, Some(looked_up.as_str()))
    } else {
        match spec.split_once('=') {
            Some((spec, literal)) => (spec, Some(literal)),
            None => (spec, value),
        }
    };
    // The type is the first of its characters after the first character
    // of the name, which may itself start with `#`.
    let kind_at = spec
        .char_indices()
        .skip(1)
        .find(|(_, c)| ":;.#?![".contains(*c))
        .map(|(i, _)| i);
    let (prop, kind, offset) = match kind_at {
        Some(i) => (&spec[..i], spec[i..].chars().next(), &spec[i + 1..]),
        None => (spec, None, ""),
    };
    let node = tree
        .node_mut(path)
        .ok_or_else(|| format!("the parameter {name} names {path}, which the tree lacks"))?;
    let bad = || format!("the parameter {name}: {value:?} is no value for {prop}");
    match kind {
        None => {
            let text = match (prop, truth(value)) {
                ("status", Some(on)) => if on { "okay" } else { "disabled" }.to_string(),
                _ => value.unwrap_or_default().to_string(),
            };
            if prop == "bootargs" {
                // A string for `bootargs` is added to its end: the tree's
                // own arguments stay (*measured*: the kernel command line
                // of a Pi 4B with `dtparam=audio=on` has the tree's
                // `snd_bcm2835.enable_headphones=0`, then the `=1` of the
                // parameter).
                let old = node.string(prop).unwrap_or_default().trim().to_string();
                let joined = if old.is_empty() {
                    text.clone()
                } else {
                    format!("{old} {text}")
                };
                node.set_string(prop, &joined);
                return Ok(format!("{path}: {prop} += {text:?}"));
            }
            node.set_string(prop, &text);
            Ok(format!("{path}: {prop} = {text:?}"))
        }
        Some(c @ ('?' | '!')) => {
            let on = truth(value).ok_or_else(bad)? == (c == '?');
            if on {
                node.set(prop, Vec::new());
                Ok(format!("{path}: {prop} set"))
            } else {
                node.remove(prop);
                Ok(format!("{path}: {prop} removed"))
            }
        }
        Some('[') => {
            let hex = value.unwrap_or_default().trim();
            // Only ASCII is sliced by bytes: a guest's `config.txt` may hold
            // any text.
            if !hex.is_ascii() || !hex.len().is_multiple_of(2) {
                return Err(bad());
            }
            let bytes = (0..hex.len() / 2)
                .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16))
                .collect::<Result<Vec<u8>, _>>()
                .map_err(|_| bad())?;
            node.set(prop, bytes);
            Ok(format!("{path}: {prop} = [{hex}]"))
        }
        Some(c) => {
            let offset: usize = if offset.is_empty() {
                0
            } else {
                offset.parse().map_err(|_| {
                    format!("the parameter {name} has the offset {offset:?}, which is no number")
                })?
            };
            let number = value
                .and_then(parse_number)
                .or_else(|| truth(value).map(u64::from))
                .ok_or_else(bad)?;
            let bytes = match c {
                ':' => (number as u32).to_be_bytes().to_vec(),
                ';' => (number as u16).to_be_bytes().to_vec(),
                '.' => vec![number as u8],
                _ => number.to_be_bytes().to_vec(),
            };
            write_at(node, prop, offset, &bytes, Grow::Append)
                .map_err(|e| format!("the parameter {name}: {e}"))?;
            Ok(format!("{path}: {prop} at {offset} = {number:#x}"))
        }
    }
}

/// The entry of a lookup table (`prop{key=value,...}`) for the value of a
/// parameter. A value in single quotes may hold commas. A truth finds the
/// key `on` or `off` when the table has no entry for the word given.
fn lookup(table: &str, value: Option<&str>) -> Option<String> {
    let mut entries = Vec::new();
    let (mut key, mut text, mut quoted, mut in_value) =
        (String::new(), String::new(), false, false);
    for c in table.chars().chain([',']) {
        match c {
            '\'' => quoted = !quoted,
            ',' if !quoted => {
                entries.push((key.trim().to_string(), text.clone()));
                key.clear();
                text.clear();
                in_value = false;
            }
            '=' if !quoted && !in_value => in_value = true,
            c if in_value => text.push(c),
            c => key.push(c),
        }
    }
    let find = |wanted: &str| {
        entries
            .iter()
            .find(|(k, _)| k == wanted)
            .map(|(_, v)| v.clone())
    };
    let given = value.unwrap_or("on").trim();
    find(given).or_else(|| match truth(value) {
        Some(true) => find("on"),
        Some(false) => find("off"),
        None => None,
    })
}

/// The fragment `n` of an overlay: `fragment@n`, or `fragment-n`.
fn fragment_mut(tree: &mut Tree, n: u32) -> Option<&mut Node> {
    tree.root
        .children
        .iter_mut()
        .find(|c| c.name == format!("fragment@{n}") || c.name == format!("fragment-{n}"))
}

/// An entry of an override with phandle 0: enable and disable fragments by
/// renaming their `__overlay__` to `__dormant__` and back.
fn fragments(
    tree: &mut Tree,
    name: &str,
    spec: &str,
    value: Option<&str>,
) -> Result<Vec<String>, String> {
    let on = truth(value).ok_or_else(|| format!("the parameter {name}: {value:?} is no truth"))?;
    let mut changes = Vec::new();
    let mut chars = spec.chars().peekable();
    while let Some(op) = chars.next() {
        let mut digits = String::new();
        while let Some(d) = chars.peek().filter(|c| c.is_ascii_digit()) {
            digits.push(*d);
            chars.next();
        }
        let n: u32 = digits
            .parse()
            .map_err(|_| format!("the parameter {name} has the fragment list {spec:?}"))?;
        let enable = match op {
            '+' if on => Some(true),
            '-' if on => Some(false),
            '+' | '-' => None,
            '=' => Some(on),
            '!' => Some(!on),
            _ => {
                return Err(format!(
                    "the parameter {name} has the fragment list {spec:?}"
                ));
            }
        };
        let Some(enable) = enable else { continue };
        let fragment = fragment_mut(tree, n)
            .ok_or_else(|| format!("the parameter {name} names fragment {n}, which is absent"))?;
        let (from, to) = if enable {
            ("__dormant__", "__overlay__")
        } else {
            ("__overlay__", "__dormant__")
        };
        if let Some(child) = fragment.child_mut(from) {
            child.name = to.to_string();
        }
        changes.push(format!(
            "fragment {n} {}",
            if enable { "enabled" } else { "disabled" }
        ));
    }
    Ok(changes)
}

/// `phandle + delta`, refused where it passes the last valid phandle
/// (`0xffffffff` is no phandle).
fn moved(phandle: u32, delta: u32) -> Result<u32, String> {
    phandle
        .checked_add(delta)
        .filter(|p| *p != u32::MAX)
        .ok_or_else(|| {
            format!("the phandle {phandle:#x} moved by {delta:#x} is past the last phandle")
        })
}

/// Add `delta` to every phandle the overlay defines.
fn renumber(node: &mut Node, delta: u32) -> Result<(), String> {
    for (name, value) in &mut node.properties {
        if (name == "phandle" || name == "linux,phandle") && value.len() == 4 {
            let old = u32::from_be_bytes(value[..4].try_into().unwrap());
            if old != 0 && old != u32::MAX {
                value.copy_from_slice(&moved(old, delta)?.to_be_bytes());
            }
        }
    }
    for child in &mut node.children {
        renumber(child, delta)?;
    }
    Ok(())
}

/// `__local_fixups__`: the same shape as the overlay, each property a list
/// of byte offsets where the overlay refers to one of its own phandles.
fn local_fixups(fixups: &Node, node: &mut Node, path: &str, delta: u32) -> Result<(), String> {
    for (name, offsets) in &fixups.properties {
        for offset in offsets.chunks(4) {
            let offset = u32::from_be_bytes(
                offset
                    .try_into()
                    .map_err(|_| format!("a local fixup of {path}:{name} is not a cell"))?,
            ) as usize;
            let value = node
                .property(name)
                .and_then(|v| v.get(offset..offset.checked_add(4)?))
                .ok_or_else(|| {
                    format!("a local fixup names {path}:{name}:{offset}, which is absent")
                })?;
            let old = u32::from_be_bytes(value.try_into().unwrap());
            write_at(
                node,
                name,
                offset,
                &moved(old, delta)?.to_be_bytes(),
                Grow::Inside,
            )?;
        }
    }
    for child in &fixups.children {
        let path = format!("{path}/{}", child.name);
        let target = node
            .child_mut(&child.name)
            .ok_or_else(|| format!("a local fixup names {path}, which is absent"))?;
        local_fixups(child, target, &path, delta)?;
    }
    Ok(())
}

/// The phandle of the base node at `path`, given one when it has none.
fn phandle_for(base: &mut Tree, path: &str, next: &mut u32) -> Result<u32, String> {
    let node = base
        .node_mut(path)
        .ok_or_else(|| format!("{path} is absent from the tree"))?;
    if let Some(phandle) = phandle_of(node) {
        return Ok(phandle);
    }
    *next = moved(*next, 1)?;
    node.set_cells("phandle", &[*next]);
    Ok(*next)
}

/// Merge `src` into `dst`: its properties replace those of the same name,
/// and its children merge into the children of the same name. A node of
/// the base tree keeps its own phandle, which the base tree refers to:
/// the overlay's `dwc2_usb` label on its `__overlay__` gives that node a
/// phandle of the overlay's (*measured* in `dwc2.dtbo`), used only by the
/// overlay's own parameters, which are applied before the merge.
fn merge(dst: &mut Node, src: &Node) {
    let keeps = phandle_of(dst).is_some();
    for (name, value) in &src.properties {
        if keeps && (name == "phandle" || name == "linux,phandle") {
            continue;
        }
        dst.set(name, value.clone());
    }
    for child in &src.children {
        merge(dst.child_or_new(&child.name), child);
    }
}

/// Merge the overlay into `base`, after its parameters are applied. On an
/// error `base` is unchanged. The result is the target of each fragment
/// applied, for the log.
pub fn apply_overlay(base: &mut Tree, mut overlay: Tree) -> Result<Vec<String>, String> {
    let mut work = base.clone();
    let delta = max_phandle(&work);
    renumber(&mut overlay.root, delta)?;
    let take = |root: &mut Node, name: &str| {
        let at = root.children.iter().position(|c| c.name == name)?;
        Some(root.children.remove(at))
    };
    if let Some(fixups) = take(&mut overlay.root, "__local_fixups__") {
        local_fixups(&fixups, &mut overlay.root, "", delta)?;
    }
    let mut next = max_phandle(&work).max(max_phandle(&overlay));
    if let Some(fixups) = take(&mut overlay.root, "__fixups__") {
        for (label, places) in &fixups.properties {
            let path = work
                .node("/__symbols__")
                .and_then(|s| s.string(label))
                .map(str::to_string)
                .ok_or_else(|| format!("the base tree has no label {label}"))?;
            let phandle = phandle_for(&mut work, &path, &mut next)
                .map_err(|e| format!("the label {label}: {e}"))?;
            for place in strings(places) {
                let mut parts = place.rsplitn(3, ':');
                let (offset, prop, node) = (parts.next(), parts.next(), parts.next());
                let (Some(offset), Some(prop), Some(node)) = (offset, prop, node) else {
                    return Err(format!("the fixup {place:?} of {label} is malformed"));
                };
                let offset: usize = offset
                    .parse()
                    .map_err(|_| format!("the fixup {place:?} of {label} has no offset"))?;
                let target = overlay
                    .node_mut(node)
                    .ok_or_else(|| format!("the fixup {place:?} names a node the overlay lacks"))?;
                write_at(target, prop, offset, &phandle.to_be_bytes(), Grow::Inside)
                    .map_err(|e| format!("the fixup {place:?} of {label}: {e}"))?;
            }
        }
    }
    let symbols = take(&mut overlay.root, "__symbols__");
    let mut targets: Vec<(String, String)> = Vec::new();
    for fragment in &overlay.root.children {
        if fragment.name.starts_with("__") {
            continue;
        }
        let Some(body) = fragment.child("__overlay__") else {
            continue;
        };
        let target = if let Some(phandle) = fragment.property("target") {
            let phandle = phandle
                .get(..4)
                .map(|b| u32::from_be_bytes(b.try_into().unwrap()))
                .ok_or_else(|| format!("{} has a target that is no phandle", fragment.name))?;
            path_of_phandle(&work, phandle).ok_or_else(|| {
                format!(
                    "{} targets phandle {phandle}, which the base tree lacks",
                    fragment.name
                )
            })?
        } else if let Some(path) = fragment.string("target-path") {
            work.resolve(path)
                .filter(|p| work.node(p).is_some())
                .ok_or_else(|| {
                    format!(
                        "{} targets {path}, which the base tree lacks",
                        fragment.name
                    )
                })?
        } else {
            return Err(format!("{} has no target", fragment.name));
        };
        let node = work.node_mut(&target).expect("the target was found");
        merge(node, body);
        // Each overlay can nest its body below the deepest node of the last
        // one: the tree is held to the depth a parsed tree has.
        if work.root.depth() > MAX_DEPTH {
            return Err(format!(
                "{} nests the tree deeper than {MAX_DEPTH} levels",
                fragment.name
            ));
        }
        targets.push((fragment.name.clone(), target));
    }
    // The overlay's labels join the base tree's, at the paths where their
    // nodes now are.
    if let Some(symbols) = symbols {
        let mut rewritten = Vec::new();
        for (label, value) in &symbols.properties {
            let path =
                String::from_utf8_lossy(value.strip_suffix(&[0]).unwrap_or(value)).into_owned();
            for (fragment, target) in &targets {
                let prefix = format!("/{fragment}/__overlay__");
                if let Some(rest) = path.strip_prefix(&prefix)
                    && (rest.is_empty() || rest.starts_with('/'))
                {
                    let target = target.trim_end_matches('/');
                    rewritten.push((label.clone(), format!("{target}{rest}")));
                }
            }
        }
        let table = work.root.child_or_new("__symbols__");
        for (label, path) in rewritten {
            table.set_string(&label, &path);
        }
    }
    *base = work;
    Ok(targets.into_iter().map(|(_, target)| target).collect())
}

/// Apply the directives of `config.txt` in order (RF7). `read` gives the
/// bytes of a file of the boot partition. An overlay is read from
/// `<dir><name>.dtbo`; `dir` is `os_prefix` and `overlay_prefix`
/// together. As on a board, an overlay or a parameter that fails is named
/// in the log and the boot goes on without it.
pub fn apply_all(
    tree: &mut Tree,
    directives: &[Directive],
    dir: &str,
    read: &mut dyn FnMut(&str) -> Option<Vec<u8>>,
    log: &mut Log,
) {
    // The overlay whose parameters the next `dtparam` lines are, and the
    // overlay itself when it is to be applied.
    let mut pending: Option<(String, Option<Tree>)> = None;
    let map = read(&format!("{dir}overlay_map.dtb")).and_then(|b| Tree::parse(&b).ok());
    for directive in directives {
        match directive {
            Directive::Overlay { name, params } => {
                finish(tree, pending.take(), log);
                if name.is_empty() {
                    log.honoured(
                        "config.txt: dtoverlay= : the dtparam lines after it are the base tree's"
                            .into(),
                    );
                    continue;
                }
                let file = mapped(map.as_ref(), name, log);
                pending = Some((name.clone(), load(name, &file, params, dir, read, log)));
            }
            Directive::Params(params) => {
                for param in params {
                    match &mut pending {
                        Some((overlay, Some(loaded))) => {
                            param_to(loaded, param, &format!("the overlay {overlay}"), log);
                        }
                        Some((overlay, None)) => log.ignored(format!(
                            "config.txt: dtparam={param} is not applied: it is a parameter of \
                             the overlay {overlay}, which is not applied"
                        )),
                        None => param_to(tree, param, "the base tree", log),
                    }
                }
            }
        }
    }
    finish(tree, pending, log);
}

/// The name of the file of the overlay `name` on a BCM2711, from the
/// overlay map of the partition (`overlay_map.dtb`, *measured* in both
/// images: a node per overlay, `renamed` for an old name, and a string
/// property `bcm2711` where the SoC has its own file, as
/// `vc4-kms-v3d` has `vc4-kms-v3d-pi4`). Without a map or an entry the
/// name is the file's.
fn mapped(map: Option<&Tree>, name: &str, log: &mut Log) -> String {
    let mut name = name.to_string();
    for _ in 0..4 {
        let Some(entry) = map.and_then(|m| m.root.child(&name)) else {
            break;
        };
        let next = entry
            .string("renamed")
            .or_else(|| entry.string("bcm2711"))
            .filter(|n| !n.is_empty());
        match next {
            Some(next) if next != name => {
                log.honoured(format!("overlay map: {name} is {next} here"));
                name = next.to_string();
            }
            _ => break,
        }
    }
    name
}

/// Read the overlay `name`, from the file `file`, and apply the parameters
/// of its line.
fn load(
    name: &str,
    file: &str,
    params: &[Param],
    dir: &str,
    read: &mut dyn FnMut(&str) -> Option<Vec<u8>>,
    log: &mut Log,
) -> Option<Tree> {
    if let Some(why) = never_applied(name).or_else(|| never_applied(file)) {
        log.ignored(format!(
            "config.txt: dtoverlay={name} is never applied: {why}"
        ));
        return None;
    }
    let file = format!("{dir}{file}.dtbo");
    let Some(bytes) = read(&file) else {
        log.ignored(format!(
            "config.txt: dtoverlay={name} is not applied: the boot partition has no {file}"
        ));
        return None;
    };
    let mut overlay = match Tree::parse(&bytes) {
        Ok(overlay) => overlay,
        Err(e) => {
            log.ignored(format!(
                "config.txt: dtoverlay={name} is not applied: {file}: {e}"
            ));
            return None;
        }
    };
    for param in params {
        param_to(&mut overlay, param, &format!("the overlay {name}"), log);
    }
    Some(overlay)
}

fn param_to(tree: &mut Tree, param: &Param, whose: &str, log: &mut Log) {
    match apply_param(tree, &param.name, param.value.as_deref()) {
        Ok(changes) => log.honoured(format!(
            "config.txt: dtparam {param} of {whose}: {}",
            changes.join(", ")
        )),
        Err(e) => log.ignored(format!(
            "config.txt: dtparam {param} of {whose} is not applied: {e}"
        )),
    }
}

fn finish(tree: &mut Tree, pending: Option<(String, Option<Tree>)>, log: &mut Log) {
    let Some((name, Some(overlay))) = pending else {
        return;
    };
    match apply_overlay(tree, overlay) {
        Ok(targets) => log.honoured(format!(
            "config.txt: dtoverlay={name} merged into {}",
            if targets.is_empty() {
                "nothing: every fragment is dormant".to_string()
            } else {
                targets.join(", ")
            }
        )),
        Err(e) => log.ignored(format!("config.txt: dtoverlay={name} is not applied: {e}")),
    }
}
