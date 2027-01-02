//! Which templates are needed, and by whom (section 5 of
//! `docs/plans/machine-install/DESIGN.md`).
//!
//! Each account has a private list: the disks of its labs and the version
//! that each one needs. It also covers labs that are stopped, which the
//! registry of the supervisor does not. In a store that accounts share, a mark
//! stands beside it for the other members: the empty file
//! `.uses/<arch>/<name>/<version>/<uid>`, which says who needs a version and
//! nothing more.
//!
//! The list comes first, then the mark, then the disk, all under the shared
//! lock of the store. So a break leaves at most a mark too many, which the next
//! correction removes.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::os::fd::AsFd as _;

use nix::unistd::{Uid, User};
use rustix::fs::{AtFlags, Mode, OFlags};
use serde::{Deserialize, Serialize};

use super::*;
use crate::template::store_view::StoredVersion;

/// The folder of the marks in a shared store.
pub const MARKS: &str = ".uses";
/// The deepest chain followed, as in [`crate::supervisor::backing`].
const MAX_DEPTH: usize = 64;

/// One disk of a lab, and one version that it needs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Use {
    /// The store, as it is configured.
    pub store: PathBuf,
    #[serde(flatten)]
    pub version: StoredVersion,
    /// The folder with the lab file.
    pub lab: PathBuf,
    /// The working data of the lab, which has the disk.
    pub data: PathBuf,
    pub disk: PathBuf,
}

/// A version that the account moved into a shared store. Labs from before can
/// need it without being in the list, so the account holds it until
/// [`TemplateStore::forget_moved`] (V8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MovedVersion {
    pub store: PathBuf,
    #[serde(flatten)]
    pub version: StoredVersion,
}

/// How a refusal names the reason of a [`MovedVersion`].
pub const UNKNOWN_LABS: &str = "labs from before the move to the shared store can need it, and \
                                vmlab does not know them (to find them: vmlab template uses \
                                --scan <folder>)";

#[derive(Debug, Default, Serialize, Deserialize)]
struct List {
    uses: Vec<Use>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    moved: Vec<MovedVersion>,
}

impl List {
    fn wants(&self, store: &Path, version: &StoredVersion) -> bool {
        let uses = self.uses.iter().map(|u| (&u.store, &u.version));
        let moved = self.moved.iter().map(|m| (&m.store, &m.version));
        uses.chain(moved).any(|(at, v)| at == store && v == version)
    }

    /// Each version of the store at `store` that needs a mark.
    fn versions<'a>(&'a self, store: &'a Path) -> impl Iterator<Item = &'a StoredVersion> {
        let uses = self.uses.iter().map(|u| (&u.store, &u.version));
        let moved = self.moved.iter().map(|m| (&m.store, &m.version));
        uses.chain(moved)
            .filter(move |(at, _)| *at == store)
            .map(|(_, version)| version)
    }
}

/// A lab whose disks are about to be made or started.
#[derive(Debug, Clone, Copy)]
pub struct Lab<'a> {
    pub root: &'a Path,
    pub data: &'a Path,
}

/// What [`TemplateStore::forget_uses`] did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Forgotten {
    pub dropped: Vec<Use>,
    /// Their disks are still there.
    pub kept: Vec<Use>,
}

/// The list of the account, held for a change.
struct HeldList {
    path: PathBuf,
    list: List,
    _lock: Flock<File>,
}

impl HeldList {
    fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            crate::durable_json::ensure_directory(dir)?;
        }
        let lock = path.with_extension("lock");
        let file = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock)
            .with_context(|| format!("opening {}", lock.display()))?;
        let lock = Flock::lock(file, FlockArg::LockExclusive)
            .map_err(|(_, errno)| anyhow!("locking {}: {errno}", lock.display()))?;
        Ok(Self {
            path: path.to_path_buf(),
            list: read_list(path)?,
            _lock: lock,
        })
    }

    fn save(&self) -> Result<()> {
        crate::durable_json::save(&self.path, &self.list)
    }
}

fn read_list(path: &Path) -> Result<List> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).with_context(|| {
            format!(
                "reading {}, the list of the templates that your labs need. Move the file away \
                 and start each lab once to make it again",
                path.display()
            )
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(List::default()),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

/// What is known about the disk of an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Disk {
    There,
    /// The folder of the lab can be read, and the disk is not in it.
    Gone,
    /// The folder is missing or cannot be read. It can be on a file system
    /// that is not mounted, so the entry counts.
    Unknown,
}

fn is_missing(path: &Path) -> bool {
    matches!(path.symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

/// Whether `dir` can be read and has something in it. The folder of a file
/// system that is not mounted is empty.
fn has_content(dir: &Path) -> bool {
    fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_some_and(|e| e.is_ok()))
}

impl Use {
    fn disk_state(&self, builds: &Path) -> Disk {
        match self.disk.symlink_metadata() {
            Ok(_) => return Disk::There,
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Disk::Unknown,
            Err(_) => {}
        }
        // vmlab makes and removes the folder of a build itself.
        if self.lab.starts_with(builds) && is_missing(&self.lab) && builds.is_dir() {
            return Disk::Gone;
        }
        let beside_the_lab_file = self.data.starts_with(&self.lab);
        // The data of a lab can be elsewhere, and then only it says something:
        // where the whole folder is missing, a destroy said so itself.
        if beside_the_lab_file {
            if is_missing(&self.lab.join(crate::paths::LAB_FILE)) || !has_content(&self.lab) {
                return Disk::Unknown;
            }
            if is_missing(&self.data) {
                return Disk::Gone;
            }
        }
        if !has_content(&self.data) {
            return Disk::Unknown;
        }
        let Ok(below) = self.disk.strip_prefix(&self.data) else {
            return Disk::Unknown;
        };
        let mut folder = self.data.clone();
        for part in below.parent().into_iter().flat_map(Path::components) {
            folder.push(part);
            if is_missing(&folder) {
                return Disk::Gone;
            }
            // A link to something that is not there, or a closed folder.
            if fs::read_dir(&folder).is_err() {
                return Disk::Unknown;
            }
        }
        Disk::Gone
    }

    /// Whether the entry can go: its disk is gone, or no longer needs the
    /// version.
    fn is_over(&self, builds: &Path) -> bool {
        match self.disk_state(builds) {
            Disk::Gone => true,
            Disk::Unknown => false,
            Disk::There => {
                let chain = Chain::of(&self.disk);
                chain.whole
                    && !chain
                        .images
                        .iter()
                        .any(|image| version_in(&self.store, image).as_ref() == Some(&self.version))
            }
        }
    }

    /// How a refusal names it, to its own account.
    fn owner(&self, unknown: bool) -> String {
        use crate::supervisor::backing::{LabDisk, LabLabel, owner};
        let folder = |path: Option<&Path>| {
            let name = path.and_then(Path::file_name);
            name.map(|name| name.to_string_lossy().into_owned())
        };
        let machine = self.disk.parent();
        let generation = machine
            .and_then(Path::parent)
            .filter(|dir| folder(dir.parent()).as_deref() == Some(crate::freeze::FREEZE_DIR))
            .and_then(|dir| folder(Some(dir))?.parse().ok());
        let disk = LabDisk {
            path: self.disk.clone(),
            machine: folder(machine).unwrap_or_default(),
            generation,
        };
        let who = owner(&LabLabel::Unregistered(self.lab.clone()), &disk);
        if unknown {
            format!(
                "{who} (that folder cannot be read. If you deleted the lab: vmlab template uses \
                 --forget {})",
                self.lab.display()
            )
        } else {
            who
        }
    }
}

/// The images that a disk is made of, the disk first.
struct Chain {
    images: Vec<PathBuf>,
    /// It was read to its end. Without that the rest is not known.
    whole: bool,
}

impl Chain {
    fn of(disk: &Path) -> Self {
        let mut images = Vec::new();
        let mut next = real(disk);
        loop {
            if images.len() == MAX_DEPTH || images.contains(&next) {
                return Self {
                    images,
                    whole: false,
                };
            }
            images.push(next.clone());
            match checked_backing(&next) {
                Ok(Some(backing)) => {
                    let dir = next.parent().unwrap_or(Path::new("/"));
                    next = real(&dir.join(backing));
                }
                end => {
                    return Self {
                        images,
                        whole: end.is_ok(),
                    };
                }
            }
        }
    }
}

/// The backing file of `image`. In a shared store it must be the one that a
/// template may have (T2), so that no other file is opened for it.
fn checked_backing(image: &Path) -> Result<Option<String>> {
    let backing = qcow2_backing_file(image)?;
    if let Some(place) = shared::locate(image)? {
        place.check_backing(backing.as_deref())?;
    }
    Ok(backing)
}

/// `path` without links, as far as it exists. In a shared store it is the
/// path as it is, because a link there is never followed (T1).
pub fn real(path: &Path) -> PathBuf {
    for above in path.ancestors() {
        if let Ok(found) = shared::real_path(above) {
            let rest = path.strip_prefix(above).unwrap_or(Path::new(""));
            return if rest.as_os_str().is_empty() {
                found
            } else {
                found.join(rest)
            };
        }
    }
    path.to_path_buf()
}

/// The version of the store at `root` that has the file `image`.
fn version_in(root: &Path, image: &Path) -> Option<StoredVersion> {
    let below = image
        .strip_prefix(real(root))
        .or_else(|_| image.strip_prefix(root))
        .ok()?;
    let mut parts = below.components().map(|part| part.as_os_str().to_str());
    let mut part = || parts.next().flatten().map(str::to_owned);
    let (arch, name, version) = (part()?, part()?, part()?);
    part()?;
    crate::template::trust::store_key(&arch, &name, Some(&version)).ok()?;
    Some(StoredVersion {
        arch,
        name,
        version,
        variant: None,
    })
}

/// An account with a mark.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holder {
    uid: u32,
    /// `None` when there is no account with this number any more.
    account: Option<String>,
}

impl Holder {
    fn of(uid: u32) -> Self {
        let account = match User::from_uid(Uid::from_raw(uid)) {
            Ok(user) => user.map(|user| user.name),
            // Not known is not deleted.
            Err(_) => Some(uid.to_string()),
        };
        Self { uid, account }
    }
}

impl std::fmt::Display for Holder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.account {
            Some(name) => write!(f, "the account {name}"),
            None => write!(f, "an account that no longer exists (uid {})", self.uid),
        }
    }
}

/// `the account anna and the account ben need it`.
fn need_it(holders: &[Holder]) -> String {
    let names: Vec<String> = holders.iter().map(Holder::to_string).collect();
    let verb = if names.len() == 1 { "needs" } else { "need" };
    format!("{} {verb} it", names.join(" and "))
}

/// The number of the account that `--used-by` names, by its name or number.
pub fn account_number(account: &str) -> Result<u32> {
    if let Some(user) = User::from_name(account).with_context(|| format!("looking up {account}"))? {
        return Ok(user.uid.as_raw());
    }
    account
        .parse()
        .map_err(|_| anyhow!("there is no account {account} on this machine"))
}

impl TemplateStore {
    /// This store with the private list of the account at `list`. A store
    /// without one records nothing.
    pub fn keeping_uses(mut self, list: PathBuf) -> Self {
        self.uses = Some(list);
        self
    }

    /// This store, where a forced removal passes over the marks of `accounts`.
    pub fn passing_marks_of(mut self, accounts: Vec<u32>) -> Self {
        if let Some(private) = &mut self.private {
            private.passing = accounts.clone();
        }
        self.passing = accounts;
        self
    }

    /// Record the versions that disks of `lab` need, and take the lock under
    /// which the disks are made. `disks` has each disk with the image that it is or
    /// will be a clone of. `None` when none of them needs a version.
    pub fn hold_for(
        &self,
        lab: Lab<'_>,
        disks: &[(PathBuf, PathBuf)],
    ) -> Result<Option<StoreLock>> {
        let Some(lock) = self.lock_for_chains(disks)? else {
            return Ok(None);
        };
        self.record_held(&lock, lab, disks)?;
        Ok(Some(lock))
    }

    /// [`Self::hold_for`] for disks that are there already: nothing is made, so
    /// no lock is kept, and none is taken when all is recorded.
    pub fn note_disks(&self, lab: Lab<'_>, disks: &[(PathBuf, PathBuf)]) -> Result<()> {
        if self.uses.is_some() {
            self.scan_disks(lab, disks)?;
        }
        Ok(())
    }

    /// Record even partial chains, but tell the scan which disks may need more.
    pub(crate) fn scan_disks(
        &self,
        lab: Lab<'_>,
        disks: &[(PathBuf, PathBuf)],
    ) -> Result<Vec<PathBuf>> {
        let mut unread = Vec::new();
        let needed = self.uses_of(lab, disks, &mut unread);
        let Some(list) = &self.uses else {
            return Ok(unread);
        };
        if needed.is_empty() {
            return Ok(unread);
        }
        let known = read_list(list)?.uses;
        let recorded = |new: &Use| {
            known.contains(new)
                && self
                    .shared_store(&new.store)
                    .is_none_or(|s| s.is_marked(&new.version))
        };
        if !needed.iter().all(recorded) {
            self.hold_for(lab, disks)?;
        }
        Ok(unread)
    }

    /// Record under a lock that the caller holds.
    pub fn record_held(
        &self,
        held: &StoreLock,
        lab: Lab<'_>,
        disks: &[(PathBuf, PathBuf)],
    ) -> Result<()> {
        let Some(list) = &self.uses else {
            return Ok(());
        };
        let needed = self.uses_of(lab, disks, &mut Vec::new());
        if needed.is_empty() {
            return Ok(());
        }
        ensure!(
            needed.iter().all(|new| held.roots.contains(&new.store)),
            "recording a use of a template needs the lock of its store"
        );
        let mut list = HeldList::open(list)?;
        let before = list.list.uses.len();
        for new in &needed {
            if !list.list.uses.contains(new) {
                list.list.uses.push(new.clone());
            }
        }
        if list.list.uses.len() != before {
            list.save()?;
        }
        for new in &needed {
            if let Some(shared) = self.shared_store(&new.store)
                && shared.holds(&new.version)
            {
                shared.set_mark(&new.version)?;
            }
        }
        Ok(())
    }

    fn lock_for_chains(&self, disks: &[(PathBuf, PathBuf)]) -> Result<Option<StoreLock>> {
        let images: Vec<PathBuf> = disks
            .iter()
            .flat_map(|(_, image)| Chain::of(image).images)
            .collect();
        let needed = |half: &&TemplateStore| {
            let root = real(&half.root);
            images
                .iter()
                .any(|image| image.starts_with(&root) || image.starts_with(&half.root))
        };
        let halves: Vec<&TemplateStore> = self.halves().filter(needed).collect();
        if halves.is_empty() {
            return Ok(None);
        }
        Ok(Some(StoreLock {
            _flocks: halves
                .iter()
                .map(|half| half.lock_as(FlockArg::LockShared))
                .collect::<Result<_>>()?,
            exclusive: false,
            roots: halves.iter().map(|half| half.root.clone()).collect(),
        }))
    }

    /// The entries that `disks` of `lab` need.
    fn uses_of(
        &self,
        lab: Lab<'_>,
        disks: &[(PathBuf, PathBuf)],
        unread: &mut Vec<PathBuf>,
    ) -> Vec<Use> {
        let mut out = Vec::new();
        for (disk, image) in disks {
            let chain = Chain::of(image);
            if !chain.whole {
                unread.push(disk.clone());
            }
            for image in chain.images {
                let found = self
                    .halves()
                    .find_map(|half| Some((half.root.clone(), version_in(&half.root, &image)?)));
                let Some((store, version)) = found else {
                    continue;
                };
                let new = Use {
                    store,
                    version,
                    lab: lab.root.to_path_buf(),
                    data: lab.data.to_path_buf(),
                    disk: disk.clone(),
                };
                if !out.contains(&new) {
                    out.push(new);
                }
            }
        }
        out
    }

    /// The store at `root` when accounts share it.
    fn shared_store(&self, root: &Path) -> Option<&TemplateStore> {
        self.halves()
            .find(|half| half.is_shared() && half.root == root)
    }

    /// Bring the list and the marks of this account in line with its disks.
    /// What cannot be read counts as used (U3). Without a change it takes no
    /// lock. Returns how many entries and marks changed.
    pub fn correct_uses(&self) -> Result<usize> {
        let Some(path) = &self.uses else {
            return Ok(0);
        };
        let builds = crate::template::build::builds_dir();
        let known = read_list(path)?;
        let over: Vec<Use> = known
            .uses
            .iter()
            .filter(|entry| entry.is_over(&builds))
            .cloned()
            .collect();
        let is_gone = |moved: &MovedVersion| {
            self.shared_store(&moved.store)
                .is_some_and(|shared| shared.lacks(&moved.version))
        };
        if over.is_empty() && !known.moved.iter().any(is_gone) && self.marks_match(&known)? {
            return Ok(0);
        }
        // Looked at again under the lock: a disk can have been made since.
        let held = self.lock_exclusive()?;
        let mut list = HeldList::open(path)?;
        let count = |list: &List| list.uses.len() + list.moved.len();
        let before = count(&list.list);
        list.list
            .uses
            .retain(|entry| !(over.contains(entry) && entry.is_over(&builds)));
        list.list.moved.retain(|moved| !is_gone(moved));
        let dropped = before - count(&list.list);
        if dropped != 0 {
            list.save()?;
        }
        Ok(dropped + self.correct_marks(&held, &list.list)?)
    }

    /// Drop the entries that `of` chooses and whose disks are not there, also
    /// when their folder cannot be read.
    pub fn forget_uses(&self, of: impl Fn(&Use) -> bool) -> Result<Forgotten> {
        let Some(path) = &self.uses else {
            return Ok(Forgotten::default());
        };
        if !read_list(path)?.uses.iter().any(&of) {
            return Ok(Forgotten::default());
        }
        let held = self.lock_exclusive()?;
        let mut list = HeldList::open(path)?;
        let mut done = Forgotten::default();
        for entry in std::mem::take(&mut list.list.uses) {
            if !of(&entry) {
                list.list.uses.push(entry);
            } else {
                match entry.disk.symlink_metadata() {
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => done.dropped.push(entry),
                    Ok(_) => {
                        list.list.uses.push(entry.clone());
                        done.kept.push(entry);
                    }
                    // It can be there. Nothing is saved yet.
                    Err(e) => {
                        return Err(e).with_context(|| {
                            format!(
                                "{} cannot be looked at, so nobody knows whether it is gone. \
                                 Nothing was changed",
                                entry.disk.display()
                            )
                        });
                    }
                }
            }
        }
        if !done.dropped.is_empty() {
            list.save()?;
            self.correct_marks(&held, &list.list)?;
        }
        Ok(done)
    }

    /// Record the disks of the lab with the data `from` also for the place that
    /// the lab is about to move to.
    pub fn copy_uses(&self, from: &Path, to: Lab<'_>) -> Result<()> {
        let Some(path) = &self.uses else {
            return Ok(());
        };
        let moved = |entry: &Use| {
            let disk = entry.disk.strip_prefix(from).ok()?;
            Some(Use {
                lab: to.root.to_path_buf(),
                data: to.data.to_path_buf(),
                disk: to.data.join(disk),
                ..entry.clone()
            })
        };
        // The marks are those of the entries that are copied.
        let mut list = HeldList::open(path)?;
        let new: Vec<Use> = list.list.uses.iter().filter_map(moved).collect();
        if new.is_empty() {
            return Ok(());
        }
        for entry in new {
            if !list.list.uses.contains(&entry) {
                list.list.uses.push(entry);
            }
        }
        list.save()
    }

    /// Hold `version`, which is about to move from the private store into this
    /// shared one: as moved, for the labs that the list does not have, and for
    /// each disk that the list has. The entries of the old place stay until a
    /// correction finds that they are over.
    pub(super) fn note_moved(&self, held: &StoreLock, version: &StoredVersion) -> Result<()> {
        ensure!(
            held.exclusive && held.covers(self),
            "recording a move needs the exclusive lock of both stores"
        );
        if let Some(path) = &self.uses {
            let mut list = HeldList::open(path)?;
            let moved = MovedVersion {
                store: self.root.clone(),
                version: version.clone(),
            };
            let old = self.private.as_ref().map(|private| private.root.clone());
            let here = |entry: &Use| Use {
                store: self.root.clone(),
                ..entry.clone()
            };
            let uses = &list.list.uses;
            let new: Vec<Use> = uses
                .iter()
                .filter(|entry| Some(&entry.store) == old.as_ref() && entry.version == *version)
                .map(here)
                .filter(|entry| !uses.contains(entry))
                .collect();
            if !new.is_empty() || !list.list.moved.contains(&moved) {
                list.list.uses.extend(new);
                if !list.list.moved.contains(&moved) {
                    list.list.moved.push(moved);
                }
                list.save()?;
            }
        }
        self.set_mark(version)
    }

    /// The versions that are held because of their move alone, or beside other
    /// reasons.
    pub fn moved_versions(&self) -> Result<Vec<MovedVersion>> {
        match &self.uses {
            Some(path) => Ok(read_list(path)?.moved),
            None => Ok(Vec::new()),
        }
    }

    /// Drop the reason "moved", because the list has all labs now. The link of a
    /// version that no disk needs goes too. Returns the versions.
    pub fn forget_moved(&self) -> Result<Vec<MovedVersion>> {
        let Some(path) = &self.uses else {
            return Ok(Vec::new());
        };
        let held = self.lock_exclusive()?;
        let mut list = HeldList::open(path)?;
        let moved = std::mem::take(&mut list.list.moved);
        if moved.is_empty() {
            return Ok(moved);
        }
        list.save()?;
        self.correct_marks(&held, &list.list)?;
        for MovedVersion { version: v, .. } in &moved {
            let Some(private) = &self.private else { break };
            let link = private.version_dir(&v.arch, &v.name, &v.version);
            if link.is_symlink() && !private.is_mine(&link) && !list.list.wants(&self.root, v) {
                fs::remove_file(&link).with_context(|| format!("deleting {}", link.display()))?;
            }
        }
        Ok(moved)
    }

    /// What the account holds, each entry with whether its disk is there.
    pub fn listed_uses(&self) -> Result<Vec<(Use, bool)>> {
        let Some(path) = &self.uses else {
            return Ok(Vec::new());
        };
        let mut uses: Vec<(Use, bool)> = read_list(path)?
            .uses
            .into_iter()
            .map(|entry| {
                let there = entry.disk.symlink_metadata().is_ok();
                (entry, there)
            })
            .collect();
        uses.sort_by_key(|(entry, _)| (entry.version.to_string(), entry.disk.clone()));
        Ok(uses)
    }

    /// Each image that a disk of the list needs, with how a refusal names the
    /// disk. `scanned` are the disks that the caller has looked at itself.
    pub fn listed_clones(
        &self,
        scanned: &std::collections::HashSet<PathBuf>,
    ) -> Result<Vec<(PathBuf, String)>> {
        self.listed_clones_in(scanned, &crate::template::build::builds_dir())
    }

    fn listed_clones_in(
        &self,
        scanned: &std::collections::HashSet<PathBuf>,
        builds: &Path,
    ) -> Result<Vec<(PathBuf, String)>> {
        let Some(path) = &self.uses else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        let list = read_list(path)?;
        for moved in &list.moved {
            let v = &moved.version;
            let dir = moved.store.join(&v.arch).join(&v.name).join(&v.version);
            let disks = disks_in(&dir).into_iter();
            out.extend(disks.map(|disk| (real(&disk), UNKNOWN_LABS.to_owned())));
        }
        for entry in list.uses {
            if scanned.contains(&real(&entry.disk)) {
                continue;
            }
            let chain = match entry.disk_state(builds) {
                Disk::Gone => continue,
                Disk::There => Some(Chain::of(&entry.disk)),
                Disk::Unknown => None,
            };
            let who = entry.owner(chain.is_none());
            match chain.filter(|chain| chain.whole) {
                Some(chain) => out.extend(chain.images.into_iter().map(|i| (i, who.clone()))),
                // Which disk of the version it needs is not known.
                None => {
                    let v = &entry.version;
                    let dir = entry.store.join(&v.arch).join(&v.name).join(&v.version);
                    // A variant is built on the base alone, and a sealed one
                    // names it by its place in the store. So a build does not
                    // stand in the way of the variant that it replaces.
                    if entry.lab.starts_with(builds) {
                        out.push((real(&dir.join(DISK_FILE)), who));
                        continue;
                    }
                    out.extend(disks_in(&dir).into_iter().map(|i| (real(&i), who.clone())));
                }
            }
        }
        Ok(out)
    }

    fn holds(&self, v: &StoredVersion) -> bool {
        found_at(&self.version_dir(&v.arch, &v.name, &v.version)).is_some_and(|f| f.is_dir())
    }

    fn marks_dir(&self, v: &StoredVersion) -> PathBuf {
        let marks = self.root.join(MARKS);
        marks.join(&v.arch).join(&v.name).join(&v.version)
    }

    /// Whether this store can be read and does not have the version.
    fn lacks(&self, v: &StoredVersion) -> bool {
        let dir = self.version_dir(&v.arch, &v.name, &v.version);
        let found = Held::entry(&dir).and_then(|dir| dir.symlink_metadata());
        // The installer makes the lock. An empty folder is not mounted.
        found_at(&self.root.join(LOCK_FILE)).is_some()
            && matches!(found, Err(e) if e.kind() == std::io::ErrorKind::NotFound)
    }

    pub(super) fn is_marked(&self, version: &StoredVersion) -> bool {
        found_at(&self.marks_dir(version).join(my_mark())).is_some()
    }

    /// Set the mark of this account. The caller holds the lock of the store.
    fn set_mark(&self, v: &StoredVersion) -> Result<()> {
        let dir = self.marks_dir(v);
        let context = || format!("marking {v} as used in {}", self.root.display());
        for _ in 0..16 {
            self.hold(&dir)?;
            self.ensure_folder(&dir).with_context(context)?;
            let folder = crate::staging::open_folder(&self.root, &dir).with_context(context)?;
            let flags =
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            match rustix::fs::openat(&folder, my_mark(), flags, Mode::from_raw_mode(0o440)) {
                Ok(mark) => {
                    let mark = File::from(mark);
                    self.share(&mark, &dir, SHARED_FILE_MODE)?;
                    mark.sync_all().with_context(context)?;
                    return folder.sync_all().with_context(context);
                }
                Err(rustix::io::Errno::EXIST) => return Ok(()),
                // Another member made the same folder at once, and theirs
                // replaced this one while it was empty.
                Err(rustix::io::Errno::NOENT) => {}
                Err(e) => return Err(e).with_context(context),
            }
        }
        bail!("{}: its folder changes all the time", context())
    }

    /// The versions that this account has a mark for.
    fn my_marks(&self) -> Result<Vec<StoredVersion>> {
        let mut out = Vec::new();
        for arch in self.mark_folders(&self.root.join(MARKS))? {
            for name in self.mark_folders(&arch)? {
                for version in self.mark_folders(&name)? {
                    if found_at(&version.join(my_mark())).is_some() {
                        // The mark is a file of the folder, as an image is.
                        let below = version.strip_prefix(self.root.join(MARKS));
                        let path = self.root.join(below.unwrap_or(&version)).join(DISK_FILE);
                        out.extend(version_in(&self.root, &path));
                    }
                }
            }
        }
        Ok(out)
    }

    /// The folders in the folder `dir` of the marks. A link is none.
    fn mark_folders(&self, dir: &Path) -> Result<Vec<PathBuf>> {
        let Some(folder) = self.hold(dir)? else {
            return Ok(Vec::new());
        };
        let context = || format!("cannot read {}", dir.display());
        let mut out = Vec::new();
        for entry in fs::read_dir(&*folder).with_context(context)? {
            let entry = entry.with_context(context)?;
            if entry.file_type().with_context(context)?.is_dir() {
                out.push(dir.join(entry.file_name()));
            }
        }
        Ok(out)
    }

    fn marks_match(&self, list: &List) -> Result<bool> {
        for half in self.halves().filter(|half| half.is_shared()) {
            let marked = |v: &StoredVersion| !half.holds(v) || half.is_marked(v);
            let wanted = |v: &StoredVersion| list.wants(&half.root, v);
            if !list.versions(&half.root).all(marked) || !half.my_marks()?.iter().all(wanted) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Set the marks that `list` needs, and remove the others of this account.
    fn correct_marks(&self, held: &StoreLock, list: &List) -> Result<usize> {
        ensure!(
            held.exclusive && held.covers(self),
            "correcting the marks needs the exclusive lock of the store"
        );
        let mut changed = 0;
        for half in self.halves().filter(|half| half.is_shared()) {
            for version in list.versions(&half.root) {
                if half.holds(version) && !half.is_marked(version) {
                    half.set_mark(version)?;
                    changed += 1;
                }
            }
            for version in half.my_marks()? {
                if !list.wants(&half.root, &version) {
                    half.remove_marks(&version, |name| name == OsStr::new(&my_mark()))?;
                    changed += 1;
                }
            }
        }
        Ok(changed)
    }

    /// Remove the marks that `which` chooses, and the folders that are empty
    /// then. The caller holds the exclusive lock, so nobody sets one meanwhile.
    fn remove_marks(&self, v: &StoredVersion, which: impl Fn(&OsStr) -> bool) -> Result<()> {
        let dir = self.marks_dir(v);
        let context = || format!("removing the marks of {v} in {}", self.root.display());
        let folder = match crate::staging::open_folder(&self.root, &dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            opened => opened.with_context(context)?,
        };
        for name in names_in(&folder).with_context(context)? {
            if which(&name) {
                rustix::fs::unlinkat(folder.as_fd(), &name, AtFlags::empty())
                    .with_context(context)?;
            }
        }
        // From the version up to the folder of all marks, which stays.
        let marks = self.root.join(MARKS);
        for empty in dir.ancestors().take_while(|above| *above != marks) {
            let (Some(above), Some(name)) = (empty.parent(), empty.file_name()) else {
                break;
            };
            let Ok(above) = crate::staging::open_folder(&self.root, above) else {
                break;
            };
            if rustix::fs::unlinkat(&above, name, AtFlags::REMOVEDIR).is_err() {
                break;
            }
        }
        Ok(())
    }

    /// A version is gone, and its marks go with it (U9).
    pub(super) fn drop_marks(&self, arch: &str, name: &str, version: &str) {
        if self.is_shared()
            && let Err(e) = self.remove_marks(&stored(arch, name, version), |_| true)
        {
            tracing::warn!("{e:#}");
        }
    }

    /// The other accounts that need a version of this store. An error when
    /// the marks cannot be read, which counts as used.
    fn holders(&self, v: &StoredVersion) -> Result<Vec<Holder>> {
        if !self.is_shared() {
            return Ok(Vec::new());
        }
        let dir = self.marks_dir(v);
        let names = crate::staging::open_folder(&self.root, &dir).and_then(|dir| names_in(&dir));
        let names = match names {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            names => names.with_context(|| {
                format!(
                    "cannot read which accounts need it in {}, so it counts as used",
                    dir.display()
                )
            })?,
        };
        let me = Uid::effective().as_raw();
        let uids: BTreeSet<u32> = names
            .iter()
            .filter_map(|name| name.to_str()?.parse().ok())
            .filter(|uid| *uid != me)
            .collect();
        Ok(uids.into_iter().map(Holder::of).collect())
    }

    /// Why a prune leaves a version alone: another account needs it.
    pub fn needed_by_others(&self, v: &StoredVersion) -> Option<String> {
        let holder = self.half(&v.arch, &v.name, &v.version);
        match holder.holders(v) {
            Ok(holders) if holders.is_empty() => None,
            Ok(holders) => Some(need_it(&holders)),
            Err(e) => Some(format!("{e:#}")),
        }
    }

    /// Refuse to `verb` (`replace`, `rebuild`) the version or the variant
    /// `reference` while another account needs the version.
    pub fn refuse_needed(
        &self,
        verb: &str,
        reference: &str,
        arch: &str,
        name: &str,
        version: &str,
    ) -> Result<()> {
        let v = stored(arch, name, version);
        if let Some(why) = self.needed_by_others(&v) {
            bail!("refusing to {verb} {reference}: {why}. Use another version");
        }
        Ok(())
    }

    /// Refuse a removal while another account needs the version. `force` passes
    /// over accounts that no longer exist, and over those that the command
    /// names too ([`Self::passing_marks_of`], U7).
    pub(super) fn refuse_removal(
        &self,
        reference: &str,
        v: &StoredVersion,
        force: bool,
    ) -> Result<()> {
        let holders = self
            .holders(v)
            .with_context(|| format!("refusing to remove template {reference}"))?;
        let there = |holder: &&Holder| holder.account.is_some();
        let passes = |holder: &Holder| {
            force && (holder.account.is_none() || self.passing.contains(&holder.uid))
        };
        if holders.iter().all(passes) {
            return Ok(());
        }
        let named: String = holders
            .iter()
            .filter(there)
            .filter_map(|holder| holder.account.as_deref())
            .map(|account| format!(" --used-by {account}"))
            .collect();
        bail!(
            "refusing to remove template {reference}: {}. To remove it anyway: vmlab template rm \
             {reference} --force{named}",
            need_it(&holders)
        );
    }
}

pub(super) fn stored(arch: &str, name: &str, version: &str) -> StoredVersion {
    StoredVersion {
        arch: arch.into(),
        name: name.into(),
        version: version.into(),
        variant: None,
    }
}

fn my_mark() -> String {
    Uid::effective().as_raw().to_string()
}

fn names_in(folder: &File) -> std::io::Result<Vec<std::ffi::OsString>> {
    use std::os::unix::ffi::OsStrExt as _;
    let mut out = Vec::new();
    for entry in rustix::fs::Dir::read_from(folder)? {
        let entry = entry?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        if name != "." && name != ".." {
            out.push(name.to_owned());
        }
    }
    Ok(out)
}

/// What is at `path`, without following a link there. In a shared store a link
/// on the way is not followed either.
pub(super) fn found_at(path: &Path) -> Option<fs::Metadata> {
    Held::entry(path).ok()?.symlink_metadata().ok()
}

/// The disks in the folder of a version, whatever its metadata says.
pub(super) fn disks_in(dir: &Path) -> Vec<PathBuf> {
    let variants = dir.join(VARIANTS_DIR);
    let mut disks = vec![dir.join(DISK_FILE)];
    if let Ok(folder) = Held::folder(&variants) {
        disks.extend(
            fs::read_dir(&*folder)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| variants.join(e.file_name()).join(DISK_FILE)),
        );
    }
    disks.retain(|disk| found_at(disk).is_some_and(|found| !found.is_dir()));
    disks
}

#[cfg(test)]
mod tests;
