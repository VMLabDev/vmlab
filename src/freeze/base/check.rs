//! The checks K1 to K7 of an import (D8), as one pure function over the
//! manifest's bytes and the facts the lab daemon gathers before it writes
//! anything (ADR-0003): the lab's own state, the machines its lab file
//! declares, and what the template store and the image cache hold. K8, the
//! digests of the unpacked entries, runs after the unpack and is not here.
//!
//! An import refuses on the first failing check only for K1, because a
//! manifest of an unknown format cannot be read further. Every other
//! difference is listed in one refusal (Q2, O2a).

use std::collections::BTreeMap;
use std::fmt;

use super::{Backing, BaseMachine, BaseManifest, FORMAT, MachineKind, ParseError};

/// The check that refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Check {
    /// The format is one this vmlab knows.
    K1,
    /// A stopped main checkout with no freeze and no disk.
    K2,
    /// Every archive machine declared, with the same kind and source.
    K3,
    /// Every disk of an archive machine declared, with the same size.
    K4,
    /// The store and the cache hold the same template and image bytes.
    K5,
    /// This host can run each machine.
    K6,
    /// Free space for the unpacked archive.
    K7,
}

/// The lab an import would install into.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LabFacts {
    /// The lab is in a linked git worktree, not its main checkout.
    pub linked_worktree: bool,
    /// The machines that run.
    pub running: Vec<String>,
    /// `.vmlab/worktree.json` exists.
    pub frozen: bool,
    /// The machines that have a disk.
    pub with_disks: Vec<String>,
    /// The named volumes the lab has already (`.vmlab/volumes/<name>/`).
    /// One the archive also holds is refused under K2 (#2690): the import
    /// would otherwise keep this lab's copy and drop the archive's in
    /// silence, as a worktree clone keeps a volume it has.
    pub with_volumes: Vec<String>,
    /// Free bytes on the file system of the lab's working data.
    pub free_bytes: u64,
}

/// One machine as the lab file declares it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredMachine {
    pub name: String,
    pub kind: MachineKind,
    /// A VM's [`crate::labd::vm::clone_source`], a container's `image =`.
    pub source: String,
    /// Its disk files, primary first.
    pub disks: Vec<DeclaredDisk>,
    /// What vmlab-hv refuses of it on this host, from
    /// [`crate::config::hypervisor::vmlab_refusals`] (K6).
    pub refusals: Vec<String>,
}

/// One declared disk file. `virtual_size` is `None` where the lab file and
/// the store do not fix one before the disk exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredDisk {
    pub name: String,
    pub virtual_size: Option<u64>,
}

/// A template version the store holds, for one reference and variant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateFact {
    /// The sha256 of each disk of its chain, the base first.
    pub disks: Vec<String>,
    /// No registry pull installed it: it was built or imported here
    /// (`pulled_from` is `None`).
    pub local: bool,
}

/// Whether a container image can be had at its pinned digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageFact {
    Cached,
    Pullable,
    /// Neither, and why.
    Unavailable(String),
}

/// What the template store and the image cache hold for the manifest's
/// backings. A reference or a digest with no entry is missing.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StoreFacts {
    /// By `(reference, variant)`.
    pub templates: BTreeMap<(String, Option<String>), TemplateFact>,
    /// By image digest.
    pub images: BTreeMap<String, ImageFact>,
}

/// Everything [`check`] reads besides the manifest.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ImportFacts {
    /// This vmlab's build, [`crate::version::BUILD`].
    pub vmlab: String,
    pub lab: LabFacts,
    pub declared: Vec<DeclaredMachine>,
    pub store: StoreFacts,
}

/// One reason to refuse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub check: Check,
    pub message: String,
}

/// Why an import does not go ahead: every refusal, in the order of the
/// checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub refusals: Vec<Refusal>,
    /// The archive's lab and commit, said once under a K3 or K4 refusal.
    pub commit_note: Option<String>,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the worktree base cannot be imported:")?;
        for r in &self.refusals {
            write!(f, "\n  {:?}: {}", r.check, r.message)?;
        }
        if let Some(note) = &self.commit_note {
            write!(f, "\n{note}")?;
        }
        Ok(())
    }
}

impl std::error::Error for Refused {}

/// The manifest, once K1 to K7 pass, and the lines the import prints.
#[derive(Debug, Clone, PartialEq)]
pub struct Accepted {
    pub manifest: BaseManifest,
    /// One line when another vmlab version wrote the archive (D8).
    pub notes: Vec<String>,
}

/// Run K1 to K7 on `base_json` against `facts`.
pub fn check(base_json: &[u8], facts: &ImportFacts) -> Result<Accepted, Refused> {
    check_inner(base_json, facts, false)
}

/// Missing bundled versions can only be checked after K8. Existing
/// conflicts and all other refusals still stop the unpack.
pub(crate) fn preflight(base_json: &[u8], facts: &ImportFacts) -> Result<Accepted, Refused> {
    check_inner(base_json, facts, true)
}

fn check_inner(
    base_json: &[u8],
    facts: &ImportFacts,
    preflight: bool,
) -> Result<Accepted, Refused> {
    let manifest = BaseManifest::parse(base_json)?;
    let mut refusals = Vec::new();
    lab(&facts.lab, &mut refusals);
    volumes(&manifest, &facts.lab, &mut refusals);
    let declared: BTreeMap<&str, &DeclaredMachine> = facts
        .declared
        .iter()
        .map(|d| (d.name.as_str(), d))
        .collect();
    for m in &manifest.machines {
        if let Some(d) = declaration(m, declared.get(m.name.as_str()).copied(), &mut refusals) {
            disks(m, d, &mut refusals);
        }
    }
    for m in &manifest.machines {
        if preflight
            && manifest.with_templates
            && let Backing::Template(t) = &m.backing
            && !facts
                .store
                .templates
                .contains_key(&(t.reference.clone(), t.variant.clone()))
        {
            continue;
        }
        backing(m, &facts.store, &mut refusals);
    }
    for m in &manifest.machines {
        if let Some(d) = declared.get(m.name.as_str()) {
            refusals.extend(d.refusals.iter().map(|why| Refusal {
                check: Check::K6,
                message: format!("{} \"{}\": {why}", m.kind, m.name),
            }));
        }
    }
    if facts.lab.free_bytes < manifest.unpacked_bytes {
        refusals.push(Refusal {
            check: Check::K7,
            message: format!(
                "the archive unpacks to {}, and the file system of the lab's working data has \
                 {} free; free at least {} more",
                bytes(manifest.unpacked_bytes),
                bytes(facts.lab.free_bytes),
                bytes(manifest.unpacked_bytes - facts.lab.free_bytes),
            ),
        });
    }
    if !refusals.is_empty() {
        refusals.sort_by_key(|r| r.check);
        let commit_note = refusals
            .iter()
            .any(|r| matches!(r.check, Check::K3 | Check::K4))
            .then(|| {
                let at = match &manifest.commit {
                    Some(c) => format!("commit {c}"),
                    None => "a checkout with no commit".to_string(),
                };
                format!(
                    "The archive was made from lab \"{}\" at {at}. Check out that commit, or \
                     export the base again from the commit this lab file is at",
                    manifest.lab
                )
            });
        return Err(Refused {
            refusals,
            commit_note,
        });
    }
    let mut notes = Vec::new();
    if manifest.vmlab != facts.vmlab {
        notes.push(format!(
            "the archive was written by vmlab {}; this is vmlab {}, which reads the same base \
             format ({FORMAT})",
            manifest.vmlab, facts.vmlab
        ));
    }
    Ok(Accepted { manifest, notes })
}

/// K2.
fn lab(lab: &LabFacts, out: &mut Vec<Refusal>) {
    let mut refuse = |message: String| {
        out.push(Refusal {
            check: Check::K2,
            message,
        })
    };
    if lab.linked_worktree {
        refuse(
            "this lab is in a linked git worktree; import a base in the main checkout, and the \
             worktree labs clone from it"
                .into(),
        );
    }
    if !lab.running.is_empty() {
        refuse(format!(
            "{} running ({}); run `vmlab down` first",
            if lab.running.len() == 1 {
                "a machine is"
            } else {
                "machines are"
            },
            lab.running.join(", ")
        ));
    }
    if lab.frozen {
        refuse(
            "the lab is frozen already (.vmlab/worktree.json); run `vmlab worktree thaw` and \
             `vmlab destroy` first"
                .into(),
        );
    }
    if !lab.with_disks.is_empty() {
        refuse(format!(
            "{} a disk ({}); run `vmlab destroy` first, which discards {}",
            if lab.with_disks.len() == 1 {
                "a machine has"
            } else {
                "machines have"
            },
            lab.with_disks.join(", "),
            if lab.with_disks.len() == 1 {
                "it"
            } else {
                "them"
            },
        ));
    }
}

/// K2, for the named volumes the archive holds and the lab has already.
fn volumes(manifest: &BaseManifest, lab: &LabFacts, out: &mut Vec<Refusal>) {
    let both: Vec<&str> = manifest
        .volumes
        .iter()
        .filter(|v| lab.with_volumes.contains(v))
        .map(String::as_str)
        .collect();
    if both.is_empty() {
        return;
    }
    out.push(Refusal {
        check: Check::K2,
        message: format!(
            "the lab has named {} the archive holds too ({}); run `vmlab destroy` first, \
             which discards {}",
            if both.len() == 1 {
                "a volume"
            } else {
                "volumes"
            },
            both.join(", "),
            if both.len() == 1 { "it" } else { "them" },
        ),
    });
}

/// K3: the machine's declaration, when it matches the archive's.
fn declaration<'a>(
    m: &BaseMachine,
    declared: Option<&'a DeclaredMachine>,
    out: &mut Vec<Refusal>,
) -> Option<&'a DeclaredMachine> {
    let mut refuse = |message: String| {
        out.push(Refusal {
            check: Check::K3,
            message,
        })
    };
    let Some(d) = declared else {
        refuse(format!(
            "{} \"{}\" made from \"{}\" is in the archive, and vmlab.wcl declares no machine \
             of that name",
            m.kind, m.name, m.source
        ));
        return None;
    };
    if d.kind != m.kind {
        refuse(format!(
            "\"{}\": the archive holds a {}, vmlab.wcl declares a {}",
            m.name, m.kind, d.kind
        ));
        return None;
    }
    if d.source != m.source {
        refuse(format!(
            "{} \"{}\": the archive's is made from \"{}\", vmlab.wcl declares \"{}\"",
            m.kind, m.name, m.source, d.source
        ));
        return None;
    }
    Some(d)
}

/// K4.
fn disks(m: &BaseMachine, d: &DeclaredMachine, out: &mut Vec<Refusal>) {
    for disk in &m.disks {
        let message = match d.disks.iter().find(|x| x.name == disk.name) {
            None => format!(
                "{} \"{}\": the archive holds {} of {}, and vmlab.wcl declares no such disk",
                m.kind,
                m.name,
                disk.name,
                bytes(disk.virtual_size)
            ),
            Some(x) => match x.virtual_size {
                Some(size) if size != disk.virtual_size => format!(
                    "{} \"{}\": {} is {} in the archive, and vmlab.wcl declares {}",
                    m.kind,
                    m.name,
                    disk.name,
                    bytes(disk.virtual_size),
                    bytes(size)
                ),
                _ => continue,
            },
        };
        out.push(Refusal {
            check: Check::K4,
            message,
        });
    }
}

/// K5.
fn backing(m: &BaseMachine, store: &StoreFacts, out: &mut Vec<Refusal>) {
    let message = match &m.backing {
        Backing::Template(t) => {
            let shown = match &t.variant {
                Some(v) => format!("{}#{v}", t.reference),
                None => t.reference.clone(),
            };
            match store
                .templates
                .get(&(t.reference.clone(), t.variant.clone()))
            {
                None => format!(
                    "vm \"{}\" is a delta over template {shown}, which the template store does \
                     not hold. Get the same bytes: `vmlab template pull` it from the registry it \
                     was published to, or `vmlab template export` it on the machine that wrote \
                     the archive and `vmlab template import` it here",
                    m.name
                ),
                Some(fact) if same_disks(&t.disks, &fact.disks) => return,
                Some(fact) if fact.local => format!(
                    "vm \"{}\" is a delta over template {shown}, and the store's {shown} was \
                     built or imported on this machine with other bytes. A template built twice \
                     from one recipe differs, and the delta fits only the bytes it was made \
                     over: `vmlab template export` it on the machine that wrote the archive, and \
                     `vmlab template import --overwrite` it here",
                    m.name
                ),
                Some(_) => format!(
                    "vm \"{}\" is a delta over template {shown}, and the store's {shown} has \
                     other bytes. `vmlab template pull --overwrite` the version the archive was \
                     made over, or `vmlab template export` it on the machine that wrote the \
                     archive and `vmlab template import --overwrite` it here",
                    m.name
                ),
            }
        }
        Backing::Image(i) => match store.images.get(&i.digest) {
            Some(ImageFact::Cached | ImageFact::Pullable) => return,
            Some(ImageFact::Unavailable(why)) => format!(
                "container \"{}\" runs image \"{}\" at {}, which is not in the image cache and \
                 cannot be pulled: {why}",
                m.name, m.source, i.digest
            ),
            None => format!(
                "container \"{}\" runs image \"{}\" at {}, which is not in the image cache and \
                 cannot be pulled",
                m.name, m.source, i.digest
            ),
        },
    };
    out.push(Refusal {
        check: Check::K5,
        message,
    });
}

/// Two digest chains, either maybe `sha256:`-prefixed, compared without case.
pub(crate) fn same_disks(a: &[String], b: &[String]) -> bool {
    let norm = |d: &String| d.strip_prefix("sha256:").unwrap_or(d).to_ascii_lowercase();
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| norm(x) == norm(y))
}

/// A byte count for a message.
fn bytes(n: u64) -> String {
    const GIB: f64 = (1u64 << 30) as f64;
    if n >= 1 << 30 {
        format!("{n} bytes ({:.1} GiB)", n as f64 / GIB)
    } else {
        format!("{n} bytes")
    }
}

impl From<ParseError> for Refused {
    fn from(e: ParseError) -> Self {
        Refused {
            refusals: vec![Refusal {
                check: Check::K1,
                message: e.to_string(),
            }],
            commit_note: None,
        }
    }
}
