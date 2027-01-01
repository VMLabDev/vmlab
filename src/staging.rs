//! Crash cleanup for staging directories and temporary files.
//!
//! In a template store that accounts share, each member can rename what is in
//! progress and put a link in its place. So modes are set, files are copied
//! and leftovers are removed through open folders, and no link is followed.

use std::ffi::{CStr, CString};
use std::fs::{self, File, Permissions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, ensure};
use nix::fcntl::{Flock, FlockArg};
use rustix::fs::{AtFlags, Mode, OFlags};
use rustix::io::Errno;
use vmlab_disk::shared;

pub(crate) const STAGING_PREFIX: &str = ".staging-";

/// The mode of a staging folder in a template store that accounts share, and
/// of each folder in it: whoever is in the group can remove what a break left
/// (M2 of `docs/plans/machine-install/DESIGN.md`).
pub(crate) const SHARED_MODE: u32 = crate::template::place::FOLDER_MODE;

/// `fs::create_dir_all`, except that a new folder in one of the mode
/// [`SHARED_MODE`] gets that mode too, whatever the umask is. The group comes
/// from the folder that it is in.
pub(crate) fn create_dir_all(dir: &Path) -> io::Result<()> {
    if dir.as_os_str().is_empty() || dir.is_dir() {
        return Ok(());
    }
    let Some(parent) = dir.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return fs::create_dir_all(dir);
    };
    let Some(name) = dir.file_name() else {
        return fs::create_dir_all(dir);
    };
    create_dir_all(parent)?;
    let parent = if shared::locate(parent)?.is_some() {
        shared::open_folder(parent)?
    } else {
        // Without the right to read it, which making a folder in it does not
        // need.
        let flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC;
        File::from(rustix::fs::open(parent, flags, Mode::empty())?)
    };
    match rustix::fs::mkdirat(&parent, name, Mode::from_raw_mode(0o777)) {
        Err(Errno::EXIST) if dir.is_dir() => return Ok(()),
        made => made?,
    }
    if is_shared(&parent)? {
        open_folder_at(&parent, name)?.set_permissions(Permissions::from_mode(SHARED_MODE))?;
    }
    Ok(())
}

fn is_shared(folder: &File) -> io::Result<bool> {
    Ok(folder.metadata()?.permissions().mode() & 0o7777 == SHARED_MODE)
}

/// Open the folder `dir`. Below `root`, which the administrator may have made
/// a link, no part of the way may be one.
pub(crate) fn open_folder(root: &Path, dir: &Path) -> io::Result<File> {
    let Ok(below) = dir.strip_prefix(root) else {
        // A store that members share is open already, or reached by another
        // way, and its rules hold there too.
        return match shared::locate(dir)? {
            Some(_) => shared::open_folder(dir),
            None => open_directory(dir),
        };
    };
    let mut folder = File::open(root)?;
    for part in below.components() {
        let Component::Normal(name) = part else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        folder = open_folder_at(&folder, name)?;
    }
    Ok(folder)
}

fn open_folder_at(parent: &File, name: impl rustix::path::Arg) -> io::Result<File> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    Ok(rustix::fs::openat(parent, name, flags, Mode::empty())?.into())
}

fn names(folder: &File) -> io::Result<Vec<CString>> {
    let mut names = Vec::new();
    for entry in rustix::fs::Dir::read_from(folder)? {
        let entry = entry?;
        let name = entry.file_name();
        if name != c"." && name != c".." {
            names.push(name.to_owned());
        }
    }
    Ok(names)
}

/// Create or replace the file at `path`, and refuse a link there. In a
/// shared store it also refuses one on the way to it.
pub(crate) fn create_file(path: &Path) -> io::Result<File> {
    File::options()
        .write(true)
        .create(true)
        .truncate(true)
        .custom_flags(nix::libc::O_NOFOLLOW)
        .open(Held::entry(path)?)
}

/// A path to change something at. In a shared store its folder is open, and
/// was opened through no link, so the path leads into this folder whatever
/// another member puts in its place meanwhile (M7). Only the last name of it
/// is looked up again. Anywhere else it is the path alone.
#[derive(Debug, Clone)]
pub(crate) struct Held {
    path: PathBuf,
    _folder: Option<std::sync::Arc<File>>,
}

impl Held {
    /// The entry `path` in its folder, which must be there in a shared store.
    pub(crate) fn entry(path: &Path) -> io::Result<Self> {
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        if shared::locate(parent)?.is_none() {
            return Ok(Self {
                path: path.to_path_buf(),
                _folder: None,
            });
        }
        Ok(Self::folder(parent)?.at(name))
    }

    /// The folder `path` itself, for the entries in it ([`HeldFolder::at`]).
    pub(crate) fn folder(path: &Path) -> io::Result<HeldFolder> {
        if shared::locate(path)?.is_none() {
            return Ok(HeldFolder(Self {
                path: path.to_path_buf(),
                _folder: None,
            }));
        }
        let folder = shared::open_folder(path)?;
        Ok(HeldFolder(Self {
            path: PathBuf::from(format!("/proc/self/fd/{}", folder.as_raw_fd())),
            _folder: Some(folder.into()),
        }))
    }
}

/// An open folder ([`Held::folder`]).
#[derive(Debug, Clone)]
pub(crate) struct HeldFolder(Held);

impl HeldFolder {
    /// The entry `name` of this folder.
    pub(crate) fn at(&self, name: impl AsRef<Path>) -> Held {
        Held {
            path: self.0.path.join(name),
            _folder: self.0._folder.clone(),
        }
    }
}

impl std::ops::Deref for HeldFolder {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0.path
    }
}

impl std::ops::Deref for Held {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.path
    }
}

impl AsRef<Path> for Held {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

/// Give the open `file` to `group` with `mode`.
pub(crate) fn share(file: &File, group: u32, mode: u32) -> io::Result<()> {
    std::os::unix::fs::fchown(file, None, Some(group))?;
    file.set_permissions(Permissions::from_mode(mode))
}

/// [`share`] for the open `folder` with [`SHARED_MODE`] and for all in it,
/// files with `file_mode`. Anything but a folder or a file with one name is
/// refused.
pub(crate) fn share_tree(folder: &File, group: u32, file_mode: u32) -> Result<()> {
    for name in names(folder)? {
        // NONBLOCK, so that a pipe does not wait for a writer.
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let entry = rustix::fs::openat(folder, &name, flags, Mode::empty())
            .map(File::from)
            .with_context(|| format!("unexpected staged file {}", name.to_string_lossy()))?;
        let found = entry.metadata()?;
        if found.is_dir() {
            share_tree(&entry, group, file_mode)?;
        } else {
            ensure!(
                found.is_file() && found.nlink() == 1,
                "unexpected staged file {}",
                name.to_string_lossy()
            );
            share(&entry, group, file_mode)?;
        }
    }
    Ok(share(folder, group, SHARED_MODE)?)
}

/// Copy all in the folder `from` into the open and empty folder `to`.
pub(crate) fn copy_tree(from: &Path, to: &File) -> io::Result<()> {
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        if entry.file_type()?.is_dir() {
            rustix::fs::mkdirat(to, &name, Mode::from_raw_mode(0o777))?;
            let folder = open_folder_at(to, &name)?;
            if is_shared(to)? {
                folder.set_permissions(Permissions::from_mode(SHARED_MODE))?;
            }
            copy_tree(&entry.path(), &folder)?;
        } else {
            let mut source = File::open(entry.path())?;
            // EXCL follows no link and takes no file that is there.
            let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC;
            let mut target: File =
                rustix::fs::openat(to, &name, flags, Mode::from_raw_mode(0o600))?.into();
            io::copy(&mut source, &mut target)?;
            target.set_permissions(source.metadata()?.permissions())?;
        }
    }
    Ok(())
}

/// A folder of its own for something in progress, removed when dropped unless
/// it was published by a rename. The flock protects it through its cleanup.
/// Locking the directory itself leaves no lock file behind when the directory
/// is published.
pub(crate) struct StagingDir {
    path: PathBuf,
    /// The folder that it is in, without the lock of that folder.
    parent: File,
    lock: Flock<File>,
}

impl StagingDir {
    pub(crate) fn create(root: &Path, prefix: &str, mode: u32) -> Result<Self> {
        Self::create_below(root, root, prefix, mode)
    }

    /// [`Self::create`] in `root`, where nothing between `top` and `root` may
    /// be a link (see [`open_folder`]).
    pub(crate) fn create_below(top: &Path, root: &Path, prefix: &str, mode: u32) -> Result<Self> {
        create_dir_all(root).with_context(|| format!("creating {}", root.display()))?;
        // The root lock closes the gap between creating the directory and
        // taking its lifetime lock. The sweep holds the same root lock.
        let root_file =
            open_folder(top, root).with_context(|| format!("opening {}", root.display()))?;
        let root_lock = lock_root_file(root_file, root)?;
        let parent = open_folder_at(&root_lock, ".")?;
        let name = format!("{prefix}{:032x}", rand::random::<u128>());
        let path = std::path::absolute(root)?.join(&name);
        rustix::fs::mkdirat(&*root_lock, &name, Mode::from_raw_mode(mode))
            .with_context(|| format!("creating {}", path.display()))?;
        let file = open_folder_at(&root_lock, &name)?;
        if mode == SHARED_MODE {
            // Without the umask, and with the bit that mkdir does not set.
            file.set_permissions(Permissions::from_mode(mode))
                .with_context(|| format!("setting the mode of {}", path.display()))?;
        }
        let lock = Flock::lock(file, FlockArg::LockExclusive)
            .map_err(|(_, err)| err)
            .with_context(|| format!("locking {}", path.display()))?;
        Ok(Self { path, parent, lock })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// The folder itself, whatever is at its path by now.
    pub(crate) fn folder(&self) -> &File {
        &self.lock
    }
}

impl Drop for StagingDir {
    fn drop(&mut self) {
        let Some(name) = self.path.file_name() else {
            return;
        };
        let name = CString::new(name.as_encoded_bytes()).expect("a file name has no NUL");
        // A published folder has another name, and is no longer ours.
        let same = open_folder_at(&self.parent, &name)
            .and_then(|found| Ok(identity(&found)? == identity(&self.lock)?));
        if matches!(same, Ok(true))
            && let Err(err) = remove_open(&self.parent, &name, &self.lock)
        {
            tracing::warn!(path = %self.path.display(), %err, "could not remove staging directory");
        }
    }
}

fn identity(file: &File) -> io::Result<(u64, u64)> {
    let found = file.metadata()?;
    Ok((found.dev(), found.ino()))
}

pub(crate) fn sweep(root: &Path, prefix: &str) -> Result<usize> {
    sweep_below(root, root, prefix)
}

/// [`sweep`] of `root`, where nothing between `top` and `root` may be a link
/// (see [`open_folder`]).
pub(crate) fn sweep_below(top: &Path, root: &Path, prefix: &str) -> Result<usize> {
    let root_lock = match open_folder(top, root) {
        Ok(file) => lock_root_file(file, root)?,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(err) => return Err(err).with_context(|| format!("opening {}", root.display())),
    };
    let names = names(&root_lock).with_context(|| format!("reading {}", root.display()))?;
    Ok(names
        .iter()
        .filter(|name| name.to_bytes().starts_with(prefix.as_bytes()) && reap(&root_lock, name))
        .count())
}

/// Remove only regular files whose names match a writer's temporary format.
/// The caller excludes concurrent writers.
pub(crate) fn sweep_files(root: &Path, matches: impl Fn(&str) -> bool) -> Result<usize> {
    let root = match Held::folder(root) {
        Ok(root) => root,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(err) => return Err(err).with_context(|| format!("reading {}", root.display())),
    };
    let root: &Path = &root;
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(err) => return Err(err).with_context(|| format!("reading {}", root.display())),
    };
    let mut removed = 0;
    for entry in entries {
        let entry = entry.with_context(|| format!("reading {}", root.display()))?;
        if entry.file_name().to_str().is_some_and(&matches) && entry.file_type()?.is_file() {
            let path = entry.path();
            match fs::remove_file(&path) {
                Ok(()) => removed += 1,
                Err(err) => {
                    tracing::warn!(path = %path.display(), %err, "could not remove temporary file")
                }
            }
        }
    }
    Ok(removed)
}

/// Remove the folder `name` of `root` unless somebody holds it.
fn reap(root: &File, name: &CStr) -> bool {
    let Ok(folder) = open_folder_at(root, name) else {
        // Another account stopped between making the folder and giving it to
        // the group: it is empty then, and only an empty folder goes.
        return rustix::fs::unlinkat(root, name, AtFlags::REMOVEDIR).is_ok();
    };
    let Ok(folder) = Flock::lock(folder, FlockArg::LockExclusiveNonblock) else {
        return false;
    };
    match remove_open(root, name, &folder) {
        Ok(()) => true,
        Err(err) => {
            tracing::warn!(name = %name.to_string_lossy(), %err, "could not remove staging directory");
            false
        }
    }
}

/// Empty the open `folder` and remove it from `parent`, where it is `name`.
/// When something else has that name by now, only the folder is emptied.
fn remove_open(parent: &File, name: &CStr, folder: &File) -> io::Result<()> {
    for entry in names(folder)? {
        match open_folder_at(folder, &entry) {
            Ok(below) => remove_open(folder, &entry, &below)?,
            // A closed folder goes when it is empty, as in `reap`.
            Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
                rustix::fs::unlinkat(folder, &entry, AtFlags::REMOVEDIR)?;
            }
            // A file or a link. This removes no folder.
            Err(_) => match rustix::fs::unlinkat(folder, &entry, AtFlags::empty()) {
                Err(Errno::NOENT) => {}
                done => done?,
            },
        }
    }
    Ok(rustix::fs::unlinkat(parent, name, AtFlags::REMOVEDIR)?)
}

fn open_directory(path: &Path) -> io::Result<File> {
    File::options()
        .read(true)
        .custom_flags(nix::libc::O_DIRECTORY | nix::libc::O_NOFOLLOW)
        .open(path)
}

fn lock_root_file(file: File, root: &Path) -> Result<Flock<File>> {
    Flock::lock(file, FlockArg::LockExclusive)
        .map_err(|(_, err)| err)
        .with_context(|| format!("locking {}", root.display()))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    fn mode(path: &Path) -> u32 {
        fs::symlink_metadata(path).unwrap().mode() & 0o7777
    }

    fn make(path: &Path, mode: u32) {
        fs::create_dir(path).unwrap();
        fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
    }

    /// A home with a key, which nothing here may touch, beside a root.
    fn home_and_root() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let (home, root) = (tmp.path().join("home"), tmp.path().join("root"));
        make(&home, 0o700);
        make(&home.join("keys"), 0o700);
        fs::write(home.join("keys/id"), "secret").unwrap();
        fs::set_permissions(home.join("keys/id"), Permissions::from_mode(0o600)).unwrap();
        make(&root, SHARED_MODE);
        (tmp, home, root)
    }

    fn assert_untouched(home: &Path) {
        assert_eq!(mode(home), 0o700);
        assert_eq!(mode(&home.join("keys")), 0o700);
        assert_eq!(mode(&home.join("keys/id")), 0o600);
        assert_eq!(fs::read(home.join("keys/id")).unwrap(), b"secret");
        assert_eq!(fs::read_dir(home).unwrap().count(), 1);
    }

    fn group() -> u32 {
        nix::unistd::getegid().as_raw()
    }

    #[test]
    fn a_closed_empty_folder_is_swept() {
        let (_tmp, _, root) = home_and_root();
        make(&root.join(".staging-top"), 0o000);
        make(&root.join(".staging-deep"), SHARED_MODE);
        make(&root.join(".staging-deep/a"), SHARED_MODE);
        fs::write(root.join(".staging-deep/a/disk"), "x").unwrap();
        make(&root.join(".staging-deep/a/closed"), 0o000);
        assert_eq!(sweep(&root, STAGING_PREFIX).unwrap(), 2);
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
    }

    #[test]
    fn the_sweep_follows_no_link() {
        let (_tmp, home, root) = home_and_root();
        symlink(&home, root.join(".staging-link")).unwrap();
        make(&root.join(".staging-a"), SHARED_MODE);
        symlink(&home, root.join(".staging-a/home")).unwrap();
        symlink(home.join("keys/id"), root.join(".staging-a/id")).unwrap();
        make(&root.join(".staging-a/closed"), 0o000);
        assert_eq!(sweep(&root, STAGING_PREFIX).unwrap(), 1);
        assert!(!root.join(".staging-a").exists());
        assert_untouched(&home);
    }

    /// The folder that is swept is itself in the shared store.
    #[test]
    fn a_link_in_place_of_the_swept_folder_is_not_followed() {
        let (tmp, _, root) = home_and_root();
        let (other, pulls) = (tmp.path().join("other"), root.join("pulls"));
        fs::create_dir_all(other.join("op-notes")).unwrap();
        symlink(&other, &pulls).unwrap();
        sweep_below(&root, &pulls, "op-").unwrap_err();
        StagingDir::create_below(&root, &pulls, "op-", SHARED_MODE)
            .err()
            .unwrap();
        assert!(other.join("op-notes").is_dir());
        assert_eq!(fs::read_dir(&other).unwrap().count(), 1);

        fs::remove_file(&pulls).unwrap();
        assert_eq!(sweep_below(&root, &pulls, "op-").unwrap(), 0);
        drop(StagingDir::create_below(&root, &pulls, "op-", SHARED_MODE).unwrap());
        make(&pulls.join("op-left"), SHARED_MODE);
        assert_eq!(sweep_below(&root, &pulls, "op-").unwrap(), 1);
    }

    /// The folder is swapped for a link after the sweep opened it.
    #[test]
    fn a_folder_swapped_for_a_link_is_not_followed_by_the_cleanup() {
        let (_tmp, home, root) = home_and_root();
        let (here, away) = (root.join(".staging-a"), root.join("away"));
        make(&here, SHARED_MODE);
        fs::write(here.join("disk"), "x").unwrap();
        let (parent, folder) = (File::open(&root).unwrap(), File::open(&here).unwrap());
        fs::rename(&here, &away).unwrap();
        symlink(&home, &here).unwrap();
        remove_open(&parent, c".staging-a", &folder).unwrap_err();
        assert_eq!(fs::read_dir(&away).unwrap().count(), 0);
        assert_untouched(&home);
    }

    /// The staging folder is swapped for a link while its owner fills it.
    #[test]
    fn a_staging_folder_swapped_for_a_link_keeps_the_target_as_it_is() {
        let (tmp, home, root) = home_and_root();
        let from = tmp.path().join("from");
        fs::create_dir_all(from.join("variants/a")).unwrap();
        fs::write(from.join("disk"), "disk").unwrap();
        fs::write(from.join("variants/a/disk"), "overlay").unwrap();
        let staging = StagingDir::create(&root, STAGING_PREFIX, SHARED_MODE).unwrap();
        let away = root.join("away");
        fs::rename(staging.path(), &away).unwrap();
        symlink(&home, staging.path()).unwrap();

        copy_tree(&from, staging.folder()).unwrap();
        share_tree(staging.folder(), group(), 0o440).unwrap();
        assert_untouched(&home);
        for (path, is) in [
            ("", SHARED_MODE),
            ("variants/a", SHARED_MODE),
            ("disk", 0o440),
        ] {
            assert_eq!(mode(&away.join(path)), is, "{path}");
        }
        assert_eq!(fs::read(away.join("variants/a/disk")).unwrap(), b"overlay");
    }

    #[test]
    fn modes_are_set_through_no_link() {
        let (_tmp, home, root) = home_and_root();
        let staged = root.join("staged");
        make(&staged, SHARED_MODE);
        let share = || share_tree(&open_folder(&root, &staged).unwrap(), group(), 0o440);
        for target in [home.clone(), home.join("keys/id")] {
            symlink(target, staged.join("link")).unwrap();
            share().unwrap_err();
            fs::remove_file(staged.join("link")).unwrap();
        }
        fs::hard_link(home.join("keys/id"), staged.join("hard")).unwrap();
        share().unwrap_err();
        fs::remove_file(staged.join("hard")).unwrap();
        share().unwrap();

        // A link at the folder itself, and one on the way to it.
        symlink(&home, root.join("link")).unwrap();
        open_folder(&root, &root.join("link")).unwrap_err();
        open_folder(&root, &root.join("link/keys")).unwrap_err();
        open_directory(&root.join("link")).unwrap_err();
        assert_untouched(&home);
    }

    /// The store itself may be a link (S6).
    #[test]
    fn the_root_may_be_a_link() {
        let (tmp, _, root) = home_and_root();
        let link = tmp.path().join("store");
        symlink(&root, &link).unwrap();
        create_dir_all(&link.join("a/b")).unwrap();
        open_folder(&link, &link.join("a/b")).unwrap();
        assert_eq!(mode(&root.join("a/b")), SHARED_MODE);
    }

    #[test]
    fn a_file_is_not_written_through_a_link() {
        let (_tmp, home, root) = home_and_root();
        symlink(home.join("keys/id"), root.join("disk")).unwrap();
        create_file(&root.join("disk")).unwrap_err();
        assert_untouched(&home);
    }
}
