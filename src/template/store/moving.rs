//! The move of an account's own templates into the store that accounts share
//! (V3 to V8 of `docs/plans/machine-install/DESIGN.md`).
//!
//! Disks of labs, snapshots and frozen generations name the old path. So each
//! version leaves a link at its old place, and no disk changes. Each step leaves
//! a store in which every version can be found, or one that
//! [`TemplateStore::recover`] makes so at the next look at it.

use std::os::unix::fs::{MetadataExt as _, symlink};

use nix::unistd::Uid;

use super::*;
use crate::template::store_view::StoredVersion;

/// What goes before a version, in its folder, while the link waits for it.
const MOVED_PREFIX: &str = ".moved-";

/// What a move would do. Nothing has changed yet.
#[derive(Debug)]
pub struct MovePlan {
    /// The real folder of the account's own store.
    pub from: PathBuf,
    /// The folder of the shared store.
    pub to: PathBuf,
    pub versions: Vec<Movable>,
    pub staying: Vec<Staying>,
    /// The room in the shared store for this account, in bytes.
    pub free: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Movable {
    pub version: StoredVersion,
    /// In bytes.
    pub size: u64,
    /// The shared store is on another file system, so this needs its room.
    pub is_copy: bool,
}

/// A version that stays in the account's own store, where it works as before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staying {
    pub version: StoredVersion,
    pub why: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Moved {
    Moved,
    /// The shared store had the same version with the same content.
    Linked,
    Stays(String),
}

/// A version folder as it was looked at.
struct Seen {
    meta: TemplateMeta,
    files: Vec<Entry>,
}

#[derive(Debug, PartialEq, Eq)]
struct Entry {
    /// From the version folder down.
    path: PathBuf,
    is_dir: bool,
    /// Device, inode, size and time of the last change of the content.
    facts: (u64, u64, u64, i64, i64),
}

impl Seen {
    fn size(&self) -> u64 {
        let files = self.files.iter().filter(|entry| !entry.is_dir);
        files.map(|entry| entry.facts.2).sum()
    }

    fn device(&self) -> Option<u64> {
        self.files.first().map(|entry| entry.facts.0)
    }

    /// The files with the content of the template, by name.
    fn content(&self) -> Vec<(&Path, u64)> {
        self.files
            .iter()
            .filter(|entry| !entry.is_dir && !is_record(&entry.path))
            .map(|entry| (entry.path.as_path(), entry.facts.2))
            .collect()
    }
}

/// The metadata, and what a break left while it was written.
fn is_record(path: &Path) -> bool {
    let name = path.to_string_lossy();
    name == META_FILE || name.starts_with(&format!(".{META_FILE}."))
}

/// Everything in the folder `dir`, in a fixed order. Only folders and files with
/// one name may be there. `owner` is the only account that may own them.
fn entries(dir: &Path, owner: Option<u32>) -> Result<Vec<Entry>> {
    fn walk(dir: &Path, below: &Path, owner: Option<u32>, out: &mut Vec<Entry>) -> Result<()> {
        let context = || format!("cannot read {}", shown(dir));
        let mut names = Vec::new();
        for entry in fs::read_dir(dir).with_context(context)? {
            names.push(entry.with_context(context)?.file_name());
        }
        names.sort();
        for name in names {
            let (path, below) = (dir.join(&name), below.join(&name));
            let found = fs::symlink_metadata(&path).with_context(context)?;
            ensure!(
                found.is_dir() || found.is_file() && found.nlink() == 1,
                "{} is a link, or is no usual file",
                below.display()
            );
            ensure!(
                owner.is_none_or(|owner| owner == found.uid()),
                "it belongs to another account, which has to run this command itself"
            );
            out.push(Entry {
                path: below.clone(),
                is_dir: found.is_dir(),
                facts: if found.is_dir() {
                    (found.dev(), found.ino(), 0, 0, 0)
                } else {
                    let changed = (found.mtime(), found.mtime_nsec());
                    (found.dev(), found.ino(), found.len(), changed.0, changed.1)
                },
            });
            if found.is_dir() {
                walk(&path, &below, owner, out)?;
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(dir, Path::new(""), owner, &mut out)?;
    Ok(out)
}

/// The records say the same, apart from times and from where each came.
fn same_record(a: &TemplateMeta, b: &TemplateMeta) -> bool {
    let plain = |meta: &TemplateMeta| {
        let mut meta = meta.clone();
        meta.created = Default::default();
        meta.origin = None;
        meta.registry = None;
        meta.pulled_from = None;
        // The bytes are compared, and a record may lack their digest.
        meta.sha256 = None;
        for variant in &mut meta.variants {
            variant.created = Default::default();
        }
        for login in &mut meta.logins {
            login.span = Default::default();
        }
        meta
    };
    plain(a) == plain(b)
}

fn same_bytes(a: &Path, b: &Path) -> Result<bool> {
    use std::io::{BufRead as _, BufReader};
    let open = |path: &Path| -> Result<_> {
        let file = shared::open(path).with_context(|| format!("cannot open {}", shown(path)))?;
        // From the disk, and not what is still in memory from a copy.
        let _ = rustix::fs::fadvise(&file, 0, None, rustix::fs::Advice::DontNeed);
        Ok(BufReader::with_capacity(1 << 20, file))
    };
    let (mut a, mut b) = (open(a)?, open(b)?);
    loop {
        let (left, right) = (a.fill_buf()?, b.fill_buf()?);
        let n = left.len().min(right.len());
        if n == 0 {
            return Ok(left.len() == right.len());
        }
        if left[..n] != right[..n] {
            return Ok(false);
        }
        a.consume(n);
        b.consume(n);
    }
}

/// The room that a copy of `size` bytes needs: 5 % more than it has.
fn room_for(size: u64) -> u64 {
    size.saturating_add(size / 20)
}

fn free_space(dir: &Path) -> Result<u64> {
    let found = nix::sys::statvfs::statvfs(dir)
        .with_context(|| format!("asking for the free space of {}", dir.display()))?;
    Ok(found
        .blocks_available()
        .saturating_mul(found.fragment_size()))
}

/// The text for a version that the disk has no room for.
pub fn no_room(size: u64, free: u64) -> String {
    format!(
        "there is too little room in the shared store: it needs {} and {} are free",
        crate::template::cli::human_size(room_for(size)),
        crate::template::cli::human_size(free)
    )
}

impl TemplateStore {
    /// What [`Self::move_version`] can move. `None` when there is no store of the
    /// account beside a shared one.
    pub fn move_plan(&self) -> Result<Option<MovePlan>> {
        let Some(private) = self.private.as_deref().filter(|_| self.is_shared()) else {
            return Ok(None);
        };
        // A copy that a break ended needs the room of the next one.
        if let Err(err) = crate::staging::sweep(&self.root, crate::staging::STAGING_PREFIX) {
            tracing::warn!(store = %self.root.display(), %err, "could not remove partial copies");
        }
        let mut plan = MovePlan {
            from: uses::real(&private.root),
            to: self.root.clone(),
            versions: Vec::new(),
            staying: Vec::new(),
            free: free_space(&self.root)?,
        };
        let device = fs::metadata(&self.root)?.dev();
        let mut free = plan.free;
        let (mut arches, mut names) = (subdirs(&private.root)?, Vec::new());
        for arch in arches.drain(..) {
            names.extend(subdirs(&arch)?);
        }
        private.recover_swaps(&names);
        for dir in names
            .iter()
            .map(|name| subdirs(name))
            .collect::<Result<Vec<_>>>()?
        {
            for dir in dir {
                let Some(version) = version_of(&dir).filter(|_| private.is_mine(&dir)) else {
                    continue;
                };
                if !dir.join(META_FILE).is_file() {
                    continue;
                }
                let stay = match look(&dir, &version) {
                    Ok(seen) => {
                        let (size, is_copy) = (seen.size(), seen.device() != Some(device));
                        let there = self.holds_version(&version);
                        if is_copy && !there && room_for(size) > free {
                            no_room(size, free)
                        } else {
                            if is_copy && !there {
                                free -= room_for(size);
                            }
                            plan.versions.push(Movable {
                                version,
                                size,
                                is_copy,
                            });
                            continue;
                        }
                    }
                    Err(error) => format!("{error:#}"),
                };
                plan.staying.push(Staying { version, why: stay });
            }
        }
        Ok(Some(plan))
    }

    fn holds_version(&self, v: &StoredVersion) -> bool {
        uses::found_at(&self.version_dir(&v.arch, &v.name, &v.version)).is_some()
    }

    /// Move one version into the shared store, and leave a link. An error or a
    /// break leaves the version where a lookup finds it.
    pub fn move_version(&self, version: &StoredVersion) -> Result<Moved> {
        self.move_with(version, &|_| {})
    }

    /// [`Self::move_version`], with `step` called after each change of a disk.
    fn move_with(&self, v: &StoredVersion, step: &dyn Fn(&str)) -> Result<Moved> {
        let private = self.private.as_deref().filter(|_| self.is_shared());
        let private = private.context("there is no own store beside a shared one")?;
        super::super::trust::store_key(&v.arch, &v.name, Some(&v.version))?;
        let from = private.version_dir(&v.arch, &v.name, &v.version);
        let to = self.version_dir(&v.arch, &v.name, &v.version);
        let seen = match look(&from, v) {
            Ok(seen) => seen,
            Err(error) => return Ok(Moved::Stays(format!("{error:#}"))),
        };
        let unchanged = || -> Result<()> {
            let same = look(&from, v).is_ok_and(|now| now.files == seen.files);
            ensure!(same, "{v} changed meanwhile. Run this again");
            Self::check_variant_builds(&from)
        };

        if self.holds_version(v) {
            let there = Held::folder(&to).with_context(|| format!("opening {}", to.display()))?;
            let before = entries(&there, None)?;
            if let Some(why) = self.differs(&from, &seen, &to, &before)? {
                return Ok(Moved::Stays(why));
            }
            let held = self.lock_exclusive()?;
            unchanged()?;
            let there = Held::folder(&to).with_context(|| format!("opening {}", to.display()))?;
            ensure!(
                entries(&there, None)? == before,
                "{v} changed in the shared store meanwhile. Run this again"
            );
            self.record_move(&held, v, &seen.meta)?;
            leave_link(&from, &to, step)?;
            return Ok(Moved::Linked);
        }

        if seen.device() == Some(fs::metadata(&self.root)?.dev()) {
            let held = self.lock_exclusive()?;
            unchanged()?;
            ensure!(
                !self.holds_version(v),
                "{v} came into the shared store meanwhile. Run this again"
            );
            self.record_move(&held, v, &seen.meta)?;
            step("recorded");
            self.share_tree(&from)?;
            step("shared");
            if self.rename_in(&from, &to, step)? {
                return Ok(Moved::Moved);
            }
            // Two parts of one file system, such as two subvolumes.
        }

        let free = free_space(&self.root)?;
        if room_for(seen.size()) > free {
            return Ok(Moved::Stays(no_room(seen.size(), free)));
        }
        let staged = self.staging_dir()?;
        crate::staging::copy_tree(&from, staged.folder())
            .with_context(|| format!("copying {v} into {}", self.root.display()))?;
        step("copied");
        self.share_open_tree(staged.folder())
            .with_context(|| cannot_share(staged.path()))?;
        let inside = Held::folder(staged.path())?;
        sync_tree(&inside, &sync_path)?;
        for entry in seen.files.iter().filter(|entry| !entry.is_dir) {
            ensure!(
                same_bytes(&from.join(&entry.path), &inside.at(&entry.path))?,
                "the copy of {} in {} is not the same. Nothing was changed",
                entry.path.display(),
                self.root.display()
            );
        }
        let held = self.lock_exclusive()?;
        unchanged()?;
        ensure!(
            !self.holds_version(v),
            "{v} came into the shared store meanwhile. Run this again"
        );
        self.record_move(&held, v, &seen.meta)?;
        let parent = to.parent().context("a version has a parent folder")?;
        self.ensure_folder(parent)?;
        let parent = self.hold_present(parent)?;
        fs::rename(Held::entry(staged.path())?, parent.at(&v.version))
            .with_context(|| format!("moving {v} into {}", self.root.display()))?;
        sync_path(&parent)?;
        step("published");
        leave_link(&from, &to, step)?;
        Ok(Moved::Moved)
    }

    /// Rename the version folder `from` into the shared store, with its link
    /// made first. `false` when no rename leads there.
    fn rename_in(&self, from: &Path, to: &Path, step: &dyn Fn(&str)) -> Result<bool> {
        let moved = || format!("moving {} to {}", from.display(), to.display());
        let parent = to.parent().context("a version has a parent folder")?;
        self.ensure_folder(parent)?;
        let into = self.hold_present(parent)?;
        let link = moved_path(from);
        symlink(to, &link).with_context(moved)?;
        sync_path(from.parent().context("a version has a parent folder")?)?;
        step("link");
        let name = to.file_name().context("a version has a name")?;
        if let Err(error) = fs::rename(from, into.at(name)) {
            let _ = fs::remove_file(&link);
            return match error.kind() {
                std::io::ErrorKind::CrossesDevices => Ok(false),
                _ => Err(error).with_context(moved),
            };
        }
        sync_path(&into)?;
        step("published");
        fs::rename(&link, from).with_context(moved)?;
        sync_path(from.parent().context("a version has a parent folder")?)?;
        step("linked");
        Ok(true)
    }

    /// Why the version at `to` of the shared store is not the one at `from`.
    fn differs(
        &self,
        from: &Path,
        seen: &Seen,
        to: &Path,
        there: &[Entry],
    ) -> Result<Option<String>> {
        let other = "the shared store has the same version with other content. This account goes \
                     on with its own one";
        let content = Seen {
            meta: match read_meta(to) {
                Ok(meta) => meta,
                Err(error) => return Ok(Some(format!("{other} ({error:#})"))),
            },
            files: Vec::new(),
        };
        let theirs: Vec<_> = there
            .iter()
            .filter(|entry| !entry.is_dir && !is_record(&entry.path))
            .map(|entry| (entry.path.as_path(), entry.facts.2))
            .collect();
        if !same_record(&seen.meta, &content.meta) || seen.content() != theirs {
            return Ok(Some(other.into()));
        }
        for (path, _) in theirs {
            if !same_bytes(&from.join(path), &to.join(path))? {
                return Ok(Some(other.into()));
            }
        }
        Ok(None)
    }

    /// Before the move: who needs the version, and the agreement to its scripts,
    /// which the account gave when it installed them (T4).
    fn record_move(&self, held: &StoreLock, v: &StoredVersion, meta: &TemplateMeta) -> Result<()> {
        self.agree(
            super::super::trust::host_scripts(meta)
                .into_iter()
                .map(|s| s.1),
        )?;
        self.note_moved(held, v)
    }

    /// Put the link of a move that a break ended in place, when the version is in
    /// the shared store. The caller holds the lock of this store.
    pub(super) fn recover_move(&self, dest: &Path) -> Result<()> {
        let link = moved_path(dest);
        let Some(shared) = self.beside.as_ref().filter(|_| link.is_symlink()) else {
            return Ok(());
        };
        let context = || format!("finishing the move of {}", dest.display());
        if dest.symlink_metadata().is_ok() {
            return fs::remove_file(&link).with_context(context);
        }
        match fs::metadata(&link) {
            Ok(_) => fs::rename(&link, dest).with_context(context)?,
            // Nothing is there although the store is. Where the store cannot be
            // read, or is not mounted, nothing is known and the link stays.
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    && shared.join(LOCK_FILE).is_file() =>
            {
                fs::remove_file(&link).with_context(context)?;
            }
            Err(error) => {
                tracing::warn!("{}: {error}", context());
                return Ok(());
            }
        }
        sync_path(dest.parent().context("a version has a parent folder")?)
    }
}

/// The version in a folder `<arch>/<name>/<version>`.
fn version_of(dir: &Path) -> Option<StoredVersion> {
    let mut parts = dir.iter().rev().map(|part| part.to_str());
    let mut part = || parts.next().flatten();
    let (version, name, arch) = (part()?, part()?, part()?);
    Some(uses::stored(arch, name, version))
}

/// Look at the version in `dir`, and fail with the reason why it cannot be in a
/// shared store: what T1 to T3 and T6 refuse there, and what is not of this
/// account.
fn look(dir: &Path, version: &StoredVersion) -> Result<Seen> {
    ensure!(
        !dir.symlink_metadata()?.is_symlink(),
        "its folder is a link that vmlab did not make"
    );
    ensure!(
        dir.symlink_metadata()?.uid() == Uid::effective().as_raw(),
        "it belongs to another account, which has to run this command itself"
    );
    let files = entries(dir, Some(Uid::effective().as_raw()))?;
    let meta = read_meta(dir)?;
    super::super::trust::names(&meta)?;
    ensure!(
        [&meta.arch, &meta.name, &meta.version] == [&version.arch, &version.name, &version.version],
        "its {META_FILE} says that it is {}/{}@{}",
        meta.arch,
        meta.name,
        meta.version
    );
    ensure!(
        !is_apple_derived(dir, &meta),
        "it was made from your Apple files, which are never shared"
    );
    for disk in uses::disks_in(dir) {
        if disk == dir.join(DISK_FILE) {
            verify_base(&disk)?;
            continue;
        }
        ensure!(
            qcow2_backing_file(&disk)?.as_deref() == Some(VARIANT_BACKING),
            "a variant is not built on the disk beside it"
        );
        refuse_qcow2_data_file(&disk)?;
    }
    Ok(Seen { meta, files })
}

/// `.moved-<version>` beside the version folder `dest`.
fn moved_path(dest: &Path) -> PathBuf {
    let version = dest.file_name().unwrap_or_default().to_string_lossy();
    dest.with_file_name(format!("{MOVED_PREFIX}{version}"))
}

/// The version whose move left `name`.
pub(super) fn moved_version(name: &str) -> Option<&str> {
    name.strip_prefix(MOVED_PREFIX)
}

/// Put a link to `to` in the place of the version folder `from`, which the
/// shared store has too. The old folder keeps the name that an interrupted
/// overwrite gives it, so that each version of vmlab puts it back after a break.
fn leave_link(from: &Path, to: &Path, step: &dyn Fn(&str)) -> Result<()> {
    let context = || format!("replacing {} by a link", from.display());
    let parent = from.parent().context("a version has a parent folder")?;
    let (_, old) = swap_paths(from);
    fs::rename(from, &old).with_context(context)?;
    step("aside");
    if let Err(error) = symlink(to, from) {
        let _ = fs::rename(&old, from);
        return Err(error).with_context(context);
    }
    sync_path(parent)?;
    step("linked");
    fs::remove_dir_all(&old).with_context(|| format!("deleting {}", old.display()))?;
    step("deleted");
    Ok(())
}

#[cfg(test)]
mod tests;
