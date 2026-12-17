//! The reading half of an import (`docs/plans/worktree-base-export/DESIGN.md`
//! D7 steps 1 to 3, #2690): the manifest read on its own before anything is
//! written, the bounded, path-checked unpack into a staging directory, the
//! digests of every unpacked file (K8), and the checks of each staged disk's
//! header and each machine's record before the rebind.
//!
//! The archive is a file from another machine, so all of it is hostile input
//! (R5). An entry is unpacked only when its path is one the manifest's
//! machines and volumes allow, as a regular file or a directory, within a
//! per-entry bound and within the bytes the manifest says the archive
//! unpacks to, which K7 already found room for. No link, device or other
//! special file is ever created. Everything unpacked is mode `0600` (a file)
//! or `0700` (a directory): a base holds the lab's secrets (D6).
//!
//! Nothing here prints a file's content: a refusal names paths and sizes only.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufReader, Read};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail, ensure};
use sha2::Digest;

use super::{
    BaseMachine, BaseManifest, DIGESTS_FILE, Digests, MANIFEST_FILE, MAX_DIGESTS_BYTES,
    MAX_MANIFEST_BYTES, MachineKind, VM_PRIMARY_DISK, archive_path,
};
use crate::freeze::{MACHINE_STATE_FILE, VOLUMES_DIR};
use crate::labd::state::MachineState;
use crate::template::qimg::EXPORT_BACKING;
use crate::template::store::{TarReader, qcow2_backing_file, refuse_qcow2_data_file, sha256_file};

/// The most a base archive unpacks to. C1 measured 1.53 GiB of delta for
/// one Windows Server VM; a template archive allows 256 GiB for one whole
/// template. A base holds many machines' deltas and volumes, so it may hold
/// more than one template, but each delta is bounded by its disk's virtual
/// size, and K7 has checked the manifest's own total against free space.
pub const MAX_ARCHIVE_BYTES: u64 = 1 << 40;

/// The largest single entry: one disk's delta, at most its virtual size.
pub const MAX_ENTRY_BYTES: u64 = 256 << 30;

/// A UEFI variable store is a few MiB; a TPM state file, a record, a
/// `clone-source` or a first-boot mark far less.
const MAX_SMALL_BYTES: u64 = 64 << 20;

/// The most entries one archive holds. Named volumes and a TPM directory
/// can hold many files.
pub const MAX_ENTRIES: usize = 1 << 18;

/// The tar headers, long names and sparse maps of [`MAX_ENTRIES`] entries.
const MAX_TAR_OVERHEAD: u64 = 512 << 20;

/// The machine files an archive may hold beside a VM's disks (D2). `tsc-hz`
/// is not among them: D4 leaves it out.
const VM_FILES: [&str; 5] = [
    "OVMF_VARS.fd",
    "OVMF_VARS.boot",
    "clone-source",
    "firstboot.done",
    MACHINE_STATE_FILE,
];

/// A VM's TPM state directory, carried whole.
const TPM_DIR: &str = "tpm-state";

/// What an entry's path allows it to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Allowed {
    /// A directory only.
    Dir,
    /// A regular file of at most `limit` bytes, or a GNU sparse file when
    /// `sparse`.
    File { limit: u64, sparse: bool },
    /// Inside a carried tree (`tpm-state/`, `volumes/<name>/`): a directory
    /// or a regular (maybe GNU sparse) file of at most `limit` bytes.
    Tree { limit: u64 },
}

/// What `path` (its components, each already one safe path component) may
/// be in an archive of `manifest`, or `None` when the format has no such
/// entry.
fn allowed(parts: &[&str], manifest: &BaseManifest) -> Option<Allowed> {
    match parts {
        [VOLUMES_DIR] => Some(Allowed::Dir),
        [VOLUMES_DIR, v] if manifest.volumes.iter().any(|n| n == v) => Some(Allowed::Dir),
        [VOLUMES_DIR, v, ..] if manifest.volumes.iter().any(|n| n == v) => Some(Allowed::Tree {
            limit: MAX_ENTRY_BYTES,
        }),
        [VOLUMES_DIR, ..] => None,
        [machine] => manifest.machine(machine).map(|_| Allowed::Dir),
        [machine, rest @ ..] => machine_entry(manifest.machine(machine)?, rest),
        [] => None,
    }
}

fn machine_entry(m: &BaseMachine, rest: &[&str]) -> Option<Allowed> {
    if let [file] = rest
        && m.disks.iter().any(|d| d.name == *file)
    {
        return Some(Allowed::File {
            limit: MAX_ENTRY_BYTES,
            sparse: true,
        });
    }
    match (m.kind, rest) {
        (MachineKind::Vm, [TPM_DIR]) => Some(Allowed::Dir),
        (MachineKind::Vm, [TPM_DIR, ..]) => Some(Allowed::Tree {
            limit: MAX_SMALL_BYTES,
        }),
        (MachineKind::Vm, [file]) if VM_FILES.contains(file) => Some(Allowed::File {
            limit: MAX_SMALL_BYTES,
            sparse: *file == "OVMF_VARS.fd",
        }),
        (MachineKind::Container, [MACHINE_STATE_FILE]) => Some(Allowed::File {
            limit: MAX_SMALL_BYTES,
            sparse: false,
        }),
        _ => None,
    }
}

/// The archive's zstd stream.
fn open(archive: &Path) -> Result<zstd::Decoder<'static, BufReader<File>>> {
    let file = File::open(archive).with_context(|| format!("cannot open {}", archive.display()))?;
    zstd::Decoder::new(file).with_context(|| {
        format!(
            "{} is not a worktree base archive (not a zstd stream)",
            archive.display()
        )
    })
}

/// An entry's path as `/`-separated safe components, or why it is not one.
fn entry_path(entry: &tar::Entry<'_, impl Read>) -> Result<String> {
    let path = entry.path().context("reading an archive entry's path")?;
    let mut parts = Vec::new();
    for c in path.components() {
        match c {
            std::path::Component::Normal(p) => parts.push(
                p.to_str()
                    .ok_or_else(|| anyhow!("an archive entry's path is not UTF-8"))?,
            ),
            std::path::Component::CurDir => {}
            _ => bail!("an archive entry's path is not relative"),
        }
    }
    let joined = parts.join("/");
    archive_path(&joined).map_err(|why| anyhow!("{why}"))?;
    Ok(joined)
}

/// Read one entry whole, within `limit` bytes.
fn read_small(
    entry: &mut tar::Entry<'_, impl Read>,
    remaining: &std::cell::Cell<u64>,
    file: &str,
    limit: usize,
) -> Result<Vec<u8>> {
    ensure!(
        entry.header().entry_type().is_file(),
        "{file} is not a regular file, so the archive is damaged"
    );
    let size = entry.size();
    ensure!(
        size <= limit as u64,
        "{file} is longer than {limit} bytes, so the archive is damaged"
    );
    let left = remaining.get();
    remaining.set(size);
    let mut bytes = Vec::with_capacity(size as usize);
    entry
        .read_to_end(&mut bytes)
        .with_context(|| format!("reading {file}"))?;
    remaining.set(left);
    Ok(bytes)
}

/// `base.json`, the archive's first entry, read on its own: what K1 to K7
/// run on before anything is written (D7 step 1).
pub fn read_manifest(archive: &Path) -> Result<Vec<u8>> {
    let remaining = std::cell::Cell::new(MAX_TAR_OVERHEAD);
    let mut tar = tar::Archive::new(TarReader {
        reader: open(archive)?,
        remaining: &remaining,
    });
    let not_a_base = || {
        anyhow!(
            "{} is not a worktree base archive: its first entry is not {MANIFEST_FILE}",
            archive.display()
        )
    };
    let mut entries = tar
        .entries()
        .with_context(|| format!("reading {}", archive.display()))?;
    let mut first = entries
        .next()
        .ok_or_else(not_a_base)?
        .with_context(|| format!("reading {}", archive.display()))?;
    if entry_path(&first).ok().as_deref() != Some(MANIFEST_FILE) {
        return Err(not_a_base());
    }
    read_small(&mut first, &remaining, MANIFEST_FILE, MAX_MANIFEST_BYTES)
}

/// What [`unpack`] wrote: every regular file by its archive path, with the
/// bytes it holds, and the archive's `digests.json`.
#[derive(Debug)]
pub struct Unpacked {
    pub files: BTreeMap<String, u64>,
    pub digests: Digests,
    /// The sha256 and length of `base.json`, which an export lists in
    /// `digests.json` too (#2689).
    pub manifest: (String, u64),
}

/// Unpack `archive` into the empty directory `dest` (D7 step 2): every entry
/// between `base.json` and `digests.json`, which must be first and last.
/// `manifest_bytes` is the `base.json` the checks ran on; an archive whose
/// first entry is now another is refused, as a file that changed under the
/// import.
pub fn unpack(
    archive: &Path,
    dest: &Path,
    manifest_bytes: &[u8],
    manifest: &BaseManifest,
) -> Result<Unpacked> {
    let damaged = |why: String| anyhow!("{why}, so the archive is damaged");
    let remaining = std::cell::Cell::new(MAX_TAR_OVERHEAD);
    let mut tar = tar::Archive::new(TarReader {
        reader: open(archive)?,
        remaining: &remaining,
    });
    let mut budget = manifest.unpacked_bytes.min(MAX_ARCHIVE_BYTES);
    let bundles = manifest.bundles();
    let mut files = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut digests = None;
    for (index, entry) in tar
        .entries()
        .with_context(|| format!("reading {}", archive.display()))?
        .enumerate()
    {
        ensure!(
            index < MAX_ENTRIES,
            "the archive holds more than {MAX_ENTRIES} entries"
        );
        let mut entry = entry.with_context(|| format!("reading {}", archive.display()))?;
        let path = entry_path(&entry)?;
        if index == 0 {
            ensure!(
                path == MANIFEST_FILE
                    && read_small(&mut entry, &remaining, MANIFEST_FILE, MAX_MANIFEST_BYTES)?
                        == manifest_bytes,
                "{} changed while it was imported: its {MANIFEST_FILE} is not the one the \
                 checks read",
                archive.display()
            );
            continue;
        }
        if digests.is_some() {
            return Err(damaged(format!("{path} follows {DIGESTS_FILE}")));
        }
        if path == DIGESTS_FILE {
            let bytes = read_small(&mut entry, &remaining, DIGESTS_FILE, MAX_DIGESTS_BYTES)?;
            digests = Some(Digests::parse(&bytes).map_err(|e| anyhow!("{e}"))?);
            continue;
        }
        let parts: Vec<&str> = path.split('/').collect();
        let allowed = if bundles.contains_key(&path) {
            Some(Allowed::File {
                limit: MAX_ENTRY_BYTES,
                sparse: false,
            })
        } else {
            allowed(&parts, manifest)
        };
        let Some(allowed) = allowed else {
            return Err(damaged(format!(
                "{path} is no entry of a worktree base of this manifest"
            )));
        };
        let kind = entry.header().entry_type();
        let target = dest.join(&path);
        if kind.is_dir() {
            ensure!(
                matches!(allowed, Allowed::Dir | Allowed::Tree { .. }),
                "{path} is a directory in the archive and must be a file, so the archive is \
                 damaged"
            );
            ensure!(
                entry.size() == 0,
                "the directory entry {path} has content, so the archive is damaged"
            );
            make_dir(&target)?;
            continue;
        }
        let (limit, sparse) = match allowed {
            Allowed::Dir => {
                return Err(damaged(format!("{path} must be a directory")));
            }
            Allowed::File { limit, sparse } => (limit, sparse),
            Allowed::Tree { limit } => (limit, true),
        };
        ensure!(
            kind.is_file() || (sparse && kind.is_gnu_sparse()),
            "{path} is not a regular file (links and special files are refused), so the archive \
             is damaged"
        );
        ensure!(seen.insert(path.clone()), "{path} is in the archive twice");
        // The logical size, holes included: what hashing reads.
        let size = entry.size();
        ensure!(
            size <= limit,
            "{path} is {size} bytes, more than the {limit} bytes an entry of its kind may hold"
        );
        ensure!(
            size <= budget,
            "the archive unpacks to more than the {} bytes its manifest names, so it is damaged",
            manifest.unpacked_bytes
        );
        budget -= size;
        if let Some(parent) = target.parent() {
            make_dir(parent)?;
        }
        // The payload may be read only while it is unpacked; unread bytes
        // never become credit for later headers.
        let left = remaining.get();
        remaining.set(size);
        ensure!(
            entry
                .unpack_in(dest)
                .with_context(|| format!("unpacking {path}"))?,
            "{path} would leave the staging directory"
        );
        remaining.set(left);
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600))
            .with_context(|| format!("chmod 600 {}", target.display()))?;
        files.insert(path, size);
    }
    let digests = digests.ok_or_else(|| damaged(format!("it ends without {DIGESTS_FILE}")))?;
    for name in bundles.keys() {
        ensure!(files.contains_key(name), "missing bundled template {name}");
    }
    Ok(Unpacked {
        files,
        digests,
        manifest: (
            hex::encode(sha2::Sha256::digest(manifest_bytes)),
            manifest_bytes.len() as u64,
        ),
    })
}

/// A directory under the staging root, mode `0700`.
fn make_dir(path: &Path) -> Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .with_context(|| format!("creating {}", path.display()))
}

/// The most differences one refusal lists before it counts the rest.
const SHOWN: usize = 20;

/// K8: every unpacked file has the size and the sha256 `digests.json` lists
/// for it, and every file it lists was unpacked. Every difference is listed.
pub fn verify(dest: &Path, unpacked: &Unpacked) -> Result<()> {
    let mut problems = Vec::new();
    for (path, size) in &unpacked.files {
        let Some(want) = unpacked.digests.get(path) else {
            problems.push(format!("{path} is not listed in {DIGESTS_FILE}"));
            continue;
        };
        if want.size != *size {
            problems.push(format!(
                "{path} holds {size} bytes, and {DIGESTS_FILE} lists {}",
                want.size
            ));
            continue;
        }
        let got = sha256_file(&dest.join(path))?;
        if got != want.sha256 {
            problems.push(format!(
                "{path} does not have the sha256 {DIGESTS_FILE} lists"
            ));
        }
    }
    for entry in unpacked.digests.entries() {
        if entry.path == MANIFEST_FILE {
            // An export lists the manifest it wrote first (#2689); the
            // import read it whole, so it is checked against those bytes.
            let (sha256, size) = &unpacked.manifest;
            if entry.size != *size || entry.sha256 != *sha256 {
                problems.push(format!(
                    "{MANIFEST_FILE} does not have the size and sha256 {DIGESTS_FILE} lists"
                ));
            }
        } else if !unpacked.files.contains_key(&entry.path) {
            problems.push(format!(
                "{} is listed in {DIGESTS_FILE} and not in the archive",
                entry.path
            ));
        }
    }
    refuse("K8", "the archive is damaged", problems)
}

/// One refusal listing `problems`, the first [`SHOWN`] of them.
fn refuse(code: &str, what: &str, problems: Vec<String>) -> Result<()> {
    if problems.is_empty() {
        return Ok(());
    }
    let mut text = format!("the worktree base cannot be imported: {what}:");
    for p in problems.iter().take(SHOWN) {
        text.push_str(&format!("\n  {code}: {p}"));
    }
    if problems.len() > SHOWN {
        text.push_str(&format!("\n  and {} more", problems.len() - SHOWN));
    }
    Err(anyhow!(text))
}

/// A VM's primary disk the import points at its local template disk (D7
/// step 3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rebind {
    pub machine: String,
    /// The staged disk.
    pub disk: PathBuf,
}

/// The header checks of D7 step 3 and the records the install keeps, over
/// the staged machines, every difference listed in one refusal:
///
/// - every disk the manifest lists is a staged regular qcow2 file with no
///   external data file and the virtual size the manifest names;
/// - a VM's primary disk names the placeholder backing [`EXPORT_BACKING`]
///   and nothing else; every other disk names no backing file (D3);
/// - every machine's `state.json` is a reduced record of the freeze point
///   (D4), a container's pinning the manifest's image and digest, and a VM's
///   `clone-source` is the manifest's source.
///
/// Answers with the primary disks to rebind.
pub fn check_staged(dest: &Path, manifest: &BaseManifest) -> Result<Vec<Rebind>> {
    let mut problems = Vec::new();
    let mut rebinds = Vec::new();
    for m in &manifest.machines {
        let dir = dest.join(&m.name);
        for d in &m.disks {
            let path = dir.join(&d.name);
            let shown = format!("{} \"{}\": {}", m.kind, m.name, d.name);
            match staged_disk(&path, d.virtual_size) {
                Err(e) => problems.push(format!("{shown}: {e:#}")),
                Ok(backing) => {
                    let primary_vm = m.kind == MachineKind::Vm && d.name == VM_PRIMARY_DISK;
                    match (primary_vm, backing.as_deref()) {
                        (true, Some(EXPORT_BACKING)) => rebinds.push(Rebind {
                            machine: m.name.clone(),
                            disk: path,
                        }),
                        (false, None) => {}
                        (true, _) => problems.push(format!(
                            "{shown} must name the backing file \"{EXPORT_BACKING}\" and names {}",
                            backing.map_or("none".to_string(), |b| format!("{b:?}"))
                        )),
                        (false, Some(b)) => problems
                            .push(format!("{shown} must name no backing file and names {b:?}")),
                    }
                }
            }
        }
        if let Err(e) = staged_record(&dir, m, &manifest.snapshot) {
            problems.push(format!("{} \"{}\": {e:#}", m.kind, m.name));
        }
    }
    refuse(
        "D7",
        "a staged machine is not what the manifest says",
        problems,
    )?;
    Ok(rebinds)
}

/// The backing name of the staged disk `path`, once it is a regular qcow2
/// file with no external data file and `virtual_size` bytes.
fn staged_disk(path: &Path, virtual_size: u64) -> Result<Option<String>> {
    ensure!(path.is_file(), "it is not in the archive");
    refuse_qcow2_data_file(path)?;
    let backing = qcow2_backing_file(path)?;
    let size = qcow2_virtual_size(path)?;
    ensure!(
        size == virtual_size,
        "its virtual size is {size} bytes, and the manifest names {virtual_size}"
    );
    Ok(backing)
}

/// The virtual size a qcow2 header records (bytes 24 to 31).
fn qcow2_virtual_size(path: &Path) -> Result<u64> {
    let mut header = [0u8; 32];
    File::open(path)
        .and_then(|mut f| f.read_exact(&mut header))
        .with_context(|| format!("reading the header of {}", path.display()))?;
    Ok(u64::from_be_bytes(
        header[24..32].try_into().expect("8 bytes"),
    ))
}

/// The staged machine's record and source agree with the manifest.
fn staged_record(dir: &Path, m: &BaseMachine, snapshot: &str) -> Result<()> {
    let path = dir.join(MACHINE_STATE_FILE);
    ensure!(path.is_file(), "it has no {MACHINE_STATE_FILE}");
    let bytes = std::fs::read(&path).with_context(|| format!("reading {MACHINE_STATE_FILE}"))?;
    let record: MachineState = serde_json::from_slice(&bytes)
        .map_err(|e| anyhow!("its {MACHINE_STATE_FILE} cannot be read ({e})"))?;
    ensure!(
        super::is_reduced(&record, snapshot),
        "its {MACHINE_STATE_FILE} is not the record of the freeze point \"{snapshot}\" alone"
    );
    match (&m.backing, m.kind) {
        (super::Backing::Image(i), MachineKind::Container) => {
            ensure!(
                record.image_ref.as_deref() == Some(m.source.as_str())
                    && record.image_digest.as_deref() == Some(i.digest.as_str()),
                "its {MACHINE_STATE_FILE} does not pin the image and digest the manifest names"
            );
        }
        _ => {
            let source = std::fs::read_to_string(dir.join("clone-source")).unwrap_or_default();
            ensure!(
                source.trim() == m.source,
                "its clone-source is not the source the manifest names"
            );
        }
    }
    Ok(())
}

/// The disks of every machine of `manifest`, as paths relative to a
/// generation directory: what the install makes read-only.
pub fn disk_paths(manifest: &BaseManifest) -> Vec<PathBuf> {
    manifest
        .machines
        .iter()
        .flat_map(|m| m.disks.iter().map(|d| Path::new(&m.name).join(&d.name)))
        .collect()
}

#[cfg(test)]
#[path = "unpack_tests.rs"]
mod tests;
