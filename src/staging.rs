//! Crash cleanup for staging directories and temporary files.

use std::fs::{self, File, Permissions};
use std::io;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

use anyhow::{Context, Result};
use nix::fcntl::{Flock, FlockArg};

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
    create_dir_all(parent)?;
    match fs::create_dir(dir) {
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists && dir.is_dir() => return Ok(()),
        made => made?,
    }
    if fs::metadata(parent)?.permissions().mode() & 0o7777 == SHARED_MODE {
        fs::set_permissions(dir, Permissions::from_mode(SHARED_MODE))?;
    }
    Ok(())
}

/// Dropping the temporary directory before the flock keeps it protected
/// through cleanup. Locking the directory itself leaves no lock file behind
/// when the directory is published by rename.
pub(crate) struct StagingDir {
    dir: tempfile::TempDir,
    _lock: Flock<File>,
}

impl StagingDir {
    pub(crate) fn create(root: &Path, prefix: &str, mode: u32) -> Result<Self> {
        create_dir_all(root).with_context(|| format!("creating {}", root.display()))?;
        // The root lock closes the gap between creating the directory and
        // taking its lifetime lock. The sweep holds the same root lock.
        let _root_lock = lock_root(root)?;
        let dir = tempfile::Builder::new()
            .prefix(prefix)
            .rand_bytes(16)
            .permissions(Permissions::from_mode(mode))
            .tempdir_in(root)?;
        if mode == SHARED_MODE {
            // Without the umask, and with the bit that mkdir does not set.
            fs::set_permissions(dir.path(), Permissions::from_mode(mode))
                .with_context(|| format!("setting the mode of {}", dir.path().display()))?;
        }
        let file = open_directory(dir.path())?;
        let lock = Flock::lock(file, FlockArg::LockExclusive)
            .map_err(|(_, err)| err)
            .with_context(|| format!("locking {}", dir.path().display()))?;
        Ok(Self { dir, _lock: lock })
    }

    pub(crate) fn path(&self) -> &Path {
        self.dir.path()
    }
}

pub(crate) fn sweep(root: &Path, prefix: &str) -> Result<usize> {
    let _root_lock = match File::open(root) {
        Ok(file) => lock_root_file(file, root)?,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(err) => return Err(err).with_context(|| format!("opening {}", root.display())),
    };
    let entries = fs::read_dir(root).with_context(|| format!("reading {}", root.display()))?;
    Ok(entries
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .as_encoded_bytes()
                .starts_with(prefix.as_bytes())
                && entry.file_type().is_ok_and(|kind| kind.is_dir())
                && reap(&entry.path())
        })
        .count())
}

/// Remove only regular files whose names match a writer's temporary format.
/// The caller excludes concurrent writers.
pub(crate) fn sweep_files(root: &Path, matches: impl Fn(&str) -> bool) -> Result<usize> {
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

fn reap(path: &Path) -> bool {
    let Ok(file) = open_directory(path) else {
        // Another account stopped between making the folder and giving it to
        // the group: it is empty then, and only an empty folder goes.
        return fs::remove_dir(path).is_ok();
    };
    let Ok(_lock) = Flock::lock(file, FlockArg::LockExclusiveNonblock) else {
        return false;
    };
    match remove_tree(path) {
        Ok(()) => true,
        Err(err) => {
            tracing::warn!(path = %path.display(), %err, "could not remove staging directory");
            false
        }
    }
}

/// `fs::remove_dir_all`, which also removes an empty folder that it may not
/// read: what is left when another account stopped between making the folder
/// and giving it to the group.
fn remove_tree(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {}
        done => return done,
    }
    if fs::remove_dir(path).is_ok() {
        return Ok(());
    }
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            remove_tree(&entry.path())?;
        } else {
            fs::remove_file(entry.path())?;
        }
    }
    fs::remove_dir(path)
}

fn open_directory(path: &Path) -> io::Result<File> {
    File::options()
        .read(true)
        .custom_flags(nix::libc::O_DIRECTORY | nix::libc::O_NOFOLLOW)
        .open(path)
}

fn lock_root(root: &Path) -> Result<Flock<File>> {
    let file = File::open(root).with_context(|| format!("opening {}", root.display()))?;
    lock_root_file(file, root)
}

fn lock_root_file(file: File, root: &Path) -> Result<Flock<File>> {
    Flock::lock(file, FlockArg::LockExclusive)
        .map_err(|(_, err)| err)
        .with_context(|| format!("locking {}", root.display()))
}
