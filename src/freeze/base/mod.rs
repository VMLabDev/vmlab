//! The worktree base archive (#2300, `docs/plans/worktree-base-export/DESIGN.md`):
//! the manifest an export writes and an import reads before it unpacks
//! anything (D2), the digests list that closes the archive, the reduced
//! record a machine's `state.json` becomes (D4), and the checks K1 to K7 an
//! import makes ([`check`], D8).
//!
//! Both files come from another machine, so both parsers treat their input
//! as hostile (R5): a bounded length, a format gate before the full parse,
//! and every name that becomes a path, and every string that reaches a
//! message, checked before anything uses it. A malformed file is an error,
//! never a panic; the fuzz target `worktree_base` holds them to that.

pub mod check;
#[cfg(any(test, fuzzing))]
pub mod fuzzing;
pub mod install;
#[cfg(test)]
pub(crate) mod testing;
pub mod unpack;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use chrono::{DateTime, Datelike, Utc};
use serde::{Deserialize, Serialize};

use crate::labd::state::MachineState;

/// The manifest, always the first entry of the archive.
pub const MANIFEST_FILE: &str = "base.json";

/// The sha256 and size of every other entry, always the last.
pub const DIGESTS_FILE: &str = "digests.json";

/// The one archive format this vmlab reads and writes (D8). It goes up when a
/// new vmlab writes a record or a file an older one would read wrongly; an
/// older one then refuses by K1 and never guesses.
pub const FORMAT: u32 = 1;

/// The generation an import always installs (D4, D7).
pub const IMPORTED_GENERATION: u32 = 1;

/// The longest `base.json` read: the machines and volumes of one lab fit
/// many times over.
pub const MAX_MANIFEST_BYTES: usize = 1 << 20;

/// The longest `digests.json` read. A named volume or a TPM directory can
/// hold many files.
pub const MAX_DIGESTS_BYTES: usize = 64 << 20;

const MAX_MACHINES: usize = 256;
const MAX_DISKS: usize = 64;
const MAX_VOLUMES: usize = 256;
const MAX_DIGEST_ENTRIES: usize = 1 << 20;
const MAX_PATH_DEPTH: usize = 64;
const MAX_PATH_BYTES: usize = 4096;
const MAX_NAME_BYTES: usize = 255;
const MAX_TEXT_BYTES: usize = 1024;

/// A primary VM disk, a container's writable layer, and the prefix and
/// suffix of a declared extra disk (`disk-<name>.qcow2`).
pub const VM_PRIMARY_DISK: &str = "disk0.qcow2";
pub const CONTAINER_DISK: &str = "scratch.qcow2";

/// Why a `base.json` or a `digests.json` is not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// Longer than the bound for its file.
    TooLarge { file: &'static str, limit: usize },
    /// Not JSON of the expected shape.
    Malformed { file: &'static str, why: String },
    /// K1: a format this vmlab does not know. `vmlab` is the version that
    /// wrote it, when the manifest names one printable enough to repeat.
    UnknownFormat { format: u64, vmlab: Option<String> },
    /// Well-formed JSON whose content breaks a rule of the format.
    Invalid { file: &'static str, why: String },
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParseError::TooLarge { file, limit } => {
                write!(
                    f,
                    "{file} is longer than {limit} bytes, so the archive is damaged"
                )
            }
            ParseError::Malformed { file, why } => {
                write!(
                    f,
                    "{file} cannot be read ({why}), so the archive is damaged"
                )
            }
            ParseError::UnknownFormat { format, vmlab } => {
                let by = match vmlab {
                    Some(v) => format!("vmlab {v}"),
                    None => "a vmlab that names no readable version".to_string(),
                };
                write!(
                    f,
                    "the archive has base format {format}, written by {by}; this vmlab ({}) \
                     reads base format {FORMAT} only. Import it with {by}, or with a vmlab \
                     that reads format {format}",
                    crate::version::BUILD
                )
            }
            ParseError::Invalid { file, why } => {
                write!(f, "{file} is not a valid worktree base manifest: {why}")
            }
        }
    }
}

impl std::error::Error for ParseError {}

/// What a machine is, which decides its disks and its backing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MachineKind {
    Vm,
    Container,
}

impl fmt::Display for MachineKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            MachineKind::Vm => "vm",
            MachineKind::Container => "container",
        })
    }
}

/// `base.json` (D2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BaseManifest {
    /// [`FORMAT`] for this design.
    pub format: u32,
    /// The vmlab build that wrote the archive.
    pub vmlab: String,
    pub created: DateTime<Utc>,
    /// The declared lab name, for a refusal message only.
    pub lab: String,
    /// The git commit of the checkout, for a refusal message only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// The freeze point's name.
    pub snapshot: String,
    /// The bytes every entry of the archive takes once unpacked, which K7
    /// needs before anything is unpacked.
    pub unpacked_bytes: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub with_templates: bool,
    pub machines: Vec<BaseMachine>,
    /// The lab's named volumes, `volumes/<name>/` in the archive.
    #[serde(default)]
    pub volumes: Vec<String>,
}

/// One machine of the archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaseMachine {
    pub name: String,
    pub kind: MachineKind,
    pub arch: String,
    /// A VM's `clone-source`, a container's `image_ref`: what the lab file
    /// must still declare (K3).
    pub source: String,
    /// Its disk files, primary first.
    pub disks: Vec<BaseDisk>,
    pub backing: Backing,
}

/// One disk file and its virtual size in bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaseDisk {
    pub name: String,
    pub virtual_size: u64,
}

/// What a machine's disk is a delta over, which the second machine must
/// hold with the same bytes (K5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backing {
    Template(TemplateBacking),
    Image(ImageBacking),
}

/// A VM's template: `<arch>/<name>@<version>`, its variant, and the sha256
/// of each template disk of the chain, the base first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateBacking {
    pub reference: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    pub disks: Vec<String>,
}

/// A container's image manifest digest, `sha256:<hex>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageBacking {
    pub digest: String,
}

/// Only what K1 needs, read before the rest so an archive of another format
/// is refused by its format and not by whatever else it changed.
#[derive(Deserialize)]
struct FormatProbe {
    format: serde_json::Value,
    #[serde(default)]
    vmlab: Option<serde_json::Value>,
}

impl BaseManifest {
    /// One store archive per distinct version, even across variants. Only
    /// generated indices become paths, never the archive's reference text.
    pub(crate) fn bundles(&self) -> BTreeMap<String, &str> {
        if !self.with_templates {
            return BTreeMap::new();
        }
        self.machines
            .iter()
            .filter_map(|m| match &m.backing {
                Backing::Template(t) => Some(t.reference.as_str()),
                Backing::Image(_) => None,
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .enumerate()
            .map(|(i, reference)| (format!("template-{i}.tar.zst"), reference))
            .collect()
    }

    /// Parse and check `base.json`: the bound, then the format gate (K1),
    /// then the shape and every rule of [`BaseManifest::validate`].
    pub fn parse(bytes: &[u8]) -> Result<Self, ParseError> {
        const FILE: &str = MANIFEST_FILE;
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(ParseError::TooLarge {
                file: FILE,
                limit: MAX_MANIFEST_BYTES,
            });
        }
        let probe: FormatProbe = serde_json::from_slice(bytes).map_err(|e| malformed(FILE, e))?;
        let Some(format) = probe.format.as_u64() else {
            return Err(ParseError::Invalid {
                file: FILE,
                why: "`format` is not a whole number".into(),
            });
        };
        if format != u64::from(FORMAT) {
            let vmlab = probe
                .vmlab
                .as_ref()
                .and_then(|v| v.as_str())
                .filter(|v| text_ok(v, 64))
                .map(str::to_string);
            return Err(ParseError::UnknownFormat { format, vmlab });
        }
        let manifest: Self = serde_json::from_slice(bytes).map_err(|e| malformed(FILE, e))?;
        manifest
            .validate()
            .map_err(|why| ParseError::Invalid { file: FILE, why })?;
        Ok(manifest)
    }

    /// The manifest as an export writes it.
    pub fn to_json(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("a manifest serialises")
    }

    /// Every rule a parsed manifest must keep. The names become paths of
    /// the import, and every string can reach a refusal message.
    pub fn validate(&self) -> Result<(), String> {
        if self.format != FORMAT {
            return Err(format!("format {} is not {FORMAT}", self.format));
        }
        text("vmlab", &self.vmlab, 64)?;
        text("lab", &self.lab, MAX_NAME_BYTES)?;
        if let Some(commit) = &self.commit {
            text("commit", commit, 64)?;
        }
        text("snapshot", &self.snapshot, MAX_NAME_BYTES)?;
        if !(1970..=9999).contains(&self.created.year()) {
            return Err("`created` is not a date between 1970 and 9999".into());
        }
        if self.machines.is_empty() {
            return Err("it holds no machine".into());
        }
        if self.machines.len() > MAX_MACHINES {
            return Err(format!("it holds more than {MAX_MACHINES} machines"));
        }
        let mut names = BTreeSet::new();
        for m in &self.machines {
            m.validate()?;
            if !names.insert(m.name.as_str()) {
                return Err(format!("machine \"{}\" is listed twice", m.name));
            }
        }
        if names.contains(crate::freeze::VOLUMES_DIR) {
            return Err(format!(
                "a machine is named \"{}\", which is the volumes directory",
                crate::freeze::VOLUMES_DIR
            ));
        }
        if self.volumes.len() > MAX_VOLUMES {
            return Err(format!("it holds more than {MAX_VOLUMES} volumes"));
        }
        let mut volumes = BTreeSet::new();
        for v in &self.volumes {
            component("volume", v)?;
            if !volumes.insert(v.as_str()) {
                return Err(format!("volume \"{v}\" is listed twice"));
            }
        }
        Ok(())
    }

    /// The machine named `name`.
    pub fn machine(&self, name: &str) -> Option<&BaseMachine> {
        self.machines.iter().find(|m| m.name == name)
    }
}

impl BaseMachine {
    fn validate(&self) -> Result<(), String> {
        if !crate::config::validate::is_dns_label(&self.name) {
            return Err(format!(
                "machine name {:?} is not a machine name",
                shown(&self.name)
            ));
        }
        let who = format!("machine \"{}\"", self.name);
        text(&format!("{who}: arch"), &self.arch, 32)?;
        text(&format!("{who}: source"), &self.source, MAX_TEXT_BYTES)?;
        if self.disks.is_empty() {
            return Err(format!("{who} has no disk"));
        }
        if self.disks.len() > MAX_DISKS {
            return Err(format!("{who} has more than {MAX_DISKS} disks"));
        }
        let mut seen = BTreeSet::new();
        for (i, d) in self.disks.iter().enumerate() {
            let ok = match (self.kind, i) {
                (MachineKind::Vm, 0) => d.name == VM_PRIMARY_DISK,
                (MachineKind::Vm, _) => extra_disk_name(&d.name).is_some(),
                (MachineKind::Container, 0) => d.name == CONTAINER_DISK,
                (MachineKind::Container, _) => false,
            };
            if !ok {
                return Err(format!(
                    "{who}: disk {:?} is not a {} disk in that place",
                    shown(&d.name),
                    self.kind
                ));
            }
            if d.virtual_size == 0 {
                return Err(format!("{who}: disk {} has no size", d.name));
            }
            if !seen.insert(d.name.as_str()) {
                return Err(format!("{who}: disk {} is listed twice", d.name));
            }
        }
        match (&self.backing, self.kind) {
            (Backing::Template(t), MachineKind::Vm) => t.validate(&who),
            (Backing::Image(i), MachineKind::Container) => {
                if sha256_hex(i.digest.strip_prefix("sha256:").unwrap_or("")) {
                    Ok(())
                } else {
                    Err(format!("{who}: the image digest is not `sha256:<hex>`"))
                }
            }
            (_, kind) => Err(format!("{who}: a {kind} with the backing of another kind")),
        }
    }
}

impl TemplateBacking {
    fn validate(&self, who: &str) -> Result<(), String> {
        text(&format!("{who}: template"), &self.reference, MAX_TEXT_BYTES)?;
        let shaped = self.reference.split_once('/').is_some_and(|(arch, rest)| {
            !arch.is_empty()
                && rest
                    .split_once('@')
                    .is_some_and(|(n, v)| !n.is_empty() && !v.is_empty())
        });
        if !shaped {
            return Err(format!(
                "{who}: template {:?} is not `<arch>/<name>@<version>`",
                shown(&self.reference)
            ));
        }
        if let Some(v) = &self.variant {
            text(&format!("{who}: variant"), v, MAX_NAME_BYTES)?;
        }
        // The base disk, then the variant's overlay when there is a variant.
        let want = 1 + usize::from(self.variant.is_some());
        if self.disks.len() != want {
            return Err(format!(
                "{who}: the template chain names {} disks, not {want}",
                self.disks.len()
            ));
        }
        if !self.disks.iter().all(|d| sha256_hex(d)) {
            return Err(format!(
                "{who}: a template disk digest is not 64 lowercase hex digits"
            ));
        }
        Ok(())
    }
}

/// The `<name>` of `disk-<name>.qcow2`, when `file` is one.
pub fn extra_disk_name(file: &str) -> Option<&str> {
    let name = file.strip_prefix("disk-")?.strip_suffix(".qcow2")?;
    component("disk", name).ok().map(|()| name)
}

/// The sha256 and size of one archive entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DigestEntry {
    /// The entry's path in the archive, relative, `/`-separated.
    pub path: String,
    pub sha256: String,
    pub size: u64,
}

/// `digests.json`: one [`DigestEntry`] for every regular file of the
/// archive before it, by path.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Digests {
    entries: BTreeMap<String, DigestEntry>,
}

#[derive(Serialize, Deserialize)]
struct DigestsFile {
    entries: Vec<DigestEntry>,
}

impl Digests {
    /// Parse and check `digests.json`: the bound, the shape, a safe relative
    /// path for each entry, listed once, and a sha256 for each.
    pub fn parse(bytes: &[u8]) -> Result<Self, ParseError> {
        const FILE: &str = DIGESTS_FILE;
        if bytes.len() > MAX_DIGESTS_BYTES {
            return Err(ParseError::TooLarge {
                file: FILE,
                limit: MAX_DIGESTS_BYTES,
            });
        }
        let file: DigestsFile = serde_json::from_slice(bytes).map_err(|e| malformed(FILE, e))?;
        let invalid = |why: String| ParseError::Invalid { file: FILE, why };
        if file.entries.len() > MAX_DIGEST_ENTRIES {
            return Err(invalid(format!("more than {MAX_DIGEST_ENTRIES} entries")));
        }
        let mut digests = Digests::default();
        for e in file.entries {
            archive_path(&e.path).map_err(invalid)?;
            if e.path == DIGESTS_FILE {
                return Err(invalid(format!("it lists {DIGESTS_FILE} itself")));
            }
            if !sha256_hex(&e.sha256) {
                return Err(invalid(format!(
                    "the digest of {} is not 64 lowercase hex digits",
                    e.path
                )));
            }
            if digests.entries.contains_key(&e.path) {
                return Err(invalid(format!("{} is listed twice", e.path)));
            }
            digests.entries.insert(e.path.clone(), e);
        }
        Ok(digests)
    }

    /// Add one entry, as an export does while it writes the archive.
    pub fn insert(&mut self, entry: DigestEntry) {
        self.entries.insert(entry.path.clone(), entry);
    }

    /// The entry for `path`.
    pub fn get(&self, path: &str) -> Option<&DigestEntry> {
        self.entries.get(path)
    }

    /// Every entry, by path.
    pub fn entries(&self) -> impl Iterator<Item = &DigestEntry> {
        self.entries.values()
    }

    /// The file as an export writes it, its entries sorted by path.
    pub fn to_json(&self) -> Vec<u8> {
        serde_json::to_vec(&DigestsFile {
            entries: self.entries.values().cloned().collect(),
        })
        .expect("a digests list serialises")
    }
}

/// A `state.json` as the archive carries it (D4): the frozen record with
/// the freeze point `snapshot` as its only snapshot, marked as the freeze
/// point of generation [`IMPORTED_GENERATION`], no capture intent and no
/// timed-out run. MACs, the hypervisor, a container's image pin and the
/// record of an agent repair stay, as [`worktree_record`] keeps them for a
/// clone (D5).
///
/// Refused when the record has no snapshot of that name, or when it is
/// online: a freeze point is offline by construction (§21.1), and an online
/// one would carry the first machine's guest RAM (D3).
///
/// [`worktree_record`]: crate::labd::freeze_clone
pub fn reduced_record(frozen: &MachineState, snapshot: &str) -> Result<MachineState, String> {
    let Some(point) = frozen.snapshots.get(snapshot) else {
        return Err(format!(
            "its record holds no snapshot \"{snapshot}\", the freeze point"
        ));
    };
    if point.online {
        return Err(format!(
            "its freeze point \"{snapshot}\" is an online snapshot"
        ));
    }
    let mut point = point.clone();
    point.freeze_point = Some(IMPORTED_GENERATION);
    point.frozen_in = None;
    point.machine_digest = None;
    let mut record = frozen.clone();
    record.snapshots = BTreeMap::from([(snapshot.to_string(), point)]);
    record.pending_snapshots.clear();
    record.timed_out_run = None;
    Ok(record)
}

/// Whether `record`, read from an archive, is a reduced record for the
/// freeze point `snapshot`, which an import requires before it installs it.
pub fn is_reduced(record: &MachineState, snapshot: &str) -> bool {
    record.timed_out_run.is_none()
        && record.pending_snapshots.is_empty()
        && record.snapshots.len() == 1
        && record.snapshots.get(snapshot).is_some_and(|s| {
            !s.online
                && s.freeze_point == Some(IMPORTED_GENERATION)
                && s.frozen_in.is_none()
                && s.machine_digest.is_none()
        })
}

fn malformed(file: &'static str, e: serde_json::Error) -> ParseError {
    ParseError::Malformed {
        file,
        why: e.to_string(),
    }
}

/// Text that can reach a message: present, bounded, and with no control
/// character that a terminal would act on.
fn text_ok(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && !s.chars().any(char::is_control)
}

fn text(what: &str, s: &str, max: usize) -> Result<(), String> {
    if text_ok(s, max) {
        Ok(())
    } else {
        Err(format!(
            "{what} is empty, longer than {max} bytes, or holds a control character"
        ))
    }
}

/// One path component the import may create: printable, bounded, no
/// separator, and not `.` or `..`.
fn component(what: &str, s: &str) -> Result<(), String> {
    let ok = text_ok(s, MAX_NAME_BYTES) && s != "." && s != ".." && !s.contains(['/', '\\']);
    if ok {
        Ok(())
    } else {
        Err(format!(
            "{what} name {:?} is not one path component",
            shown(s)
        ))
    }
}

/// A relative archive path of safe components.
pub(crate) fn archive_path(path: &str) -> Result<(), String> {
    if path.is_empty() || path.len() > MAX_PATH_BYTES {
        return Err("an entry path is empty or too long".into());
    }
    let parts: Vec<&str> = path.split('/').collect();
    if parts.len() > MAX_PATH_DEPTH {
        return Err("an entry path is too deep".into());
    }
    for p in parts {
        component("entry", p).map_err(|_| format!("entry path {:?} is not safe", shown(path)))?;
    }
    Ok(())
}

/// Lowercase hex sha256.
fn sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// A hostile string, cut short for a message; `{:?}` escapes the rest.
fn shown(s: &str) -> String {
    s.chars().take(64).collect()
}

#[cfg(test)]
mod tests;
