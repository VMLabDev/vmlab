//! Template stores that several accounts write into (section 6 of
//! `docs/plans/machine-install/DESIGN.md`).
//!
//! Each member of the group can replace a file there by a link, or write an
//! image that names a file of whoever uses it. So a process names these
//! stores once with [`protect`]. From then on each file below one is opened
//! from the folder of the store down, through no link (T1), and an image
//! there has only the backing file that a template may have (T2). Both are
//! checked on the file that is open, at each open. A path that leads into a
//! store through a link outside of it counts too.
//!
//! Without such a store nothing here changes what an open does.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};
use std::sync::RwLock;

use rustix::fs::{Mode, OFlags, ResolveFlags};
use rustix::io::Errno;

use crate::{Error, Result};

/// The stores, each as its real path.
static STORES: RwLock<Vec<PathBuf>> = RwLock::new(Vec::new());

/// The most links on the way to a file, as in the kernel.
const MAX_LINKS: usize = 40;
/// How often an open is tried again while somebody renames a folder.
const TRIES: usize = 64;
/// An open folder by its number. What is below it is opened as below a store.
const OPEN_FOLDERS: &str = "/proc/self/fd";

/// The only backing file that a variant of a template may have.
pub const VARIANT_BACKING: &str = "../../disk.qcow2";

/// Treat the folder `store` as one that other accounts write into, for the
/// life of this process. It may itself be a link.
pub fn protect(store: &Path) {
    let store = store.canonicalize().unwrap_or_else(|_| store.to_path_buf());
    let mut stores = STORES.write().unwrap_or_else(|e| e.into_inner());
    if !stores.contains(&store) {
        stores.push(store);
    }
}

/// The stores that this process protects.
pub fn stores() -> Vec<PathBuf> {
    STORES.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// A place below a store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    store: PathBuf,
    /// The path from the store down, without `..`.
    below: PathBuf,
}

/// Where `path` is in a store, `None` when it is in none. Links on the way
/// to a store are followed, and no link in one.
pub fn locate(path: &Path) -> io::Result<Option<Place>> {
    let stores = stores();
    if stores.is_empty() {
        return Ok(None);
    }
    let path = std::path::absolute(path)?;
    let mut rest = Vec::new();
    push_parts(&mut rest, &path);
    let mut here = PathBuf::from("/");
    let mut links = 0;
    let folder = path
        .strip_prefix(OPEN_FOLDERS)
        .ok()
        .and_then(|rest| rest.iter().next());
    if let Some(number) = folder {
        here = Path::new(OPEN_FOLDERS).join(number);
        // "proc", "self", "fd" and the number.
        rest.truncate(rest.len() - 4);
    }
    loop {
        if folder.is_some() || stores.contains(&here) {
            let mut below = PathBuf::new();
            for part in rest.into_iter().rev() {
                if part != ".." {
                    below.push(part);
                } else if !below.pop() {
                    return Err(refused(&path, "leaves the template store"));
                }
            }
            return Ok(Some(Place { store: here, below }));
        }
        let Some(part) = rest.pop() else {
            return Ok(None);
        };
        if part == ".." {
            here.pop();
            continue;
        }
        here.push(part);
        if let Ok(target) = fs::read_link(&here) {
            links += 1;
            if links > MAX_LINKS {
                return Err(io::Error::from_raw_os_error(Errno::LOOP.raw_os_error()));
            }
            here.pop();
            if target.is_absolute() {
                here = PathBuf::from("/");
            }
            push_parts(&mut rest, &target);
        }
    }
}

/// Put the parts of `path` on `rest`, the first one on top.
fn push_parts(rest: &mut Vec<OsString>, path: &Path) {
    rest.extend(path.components().rev().filter_map(|part| match part {
        Component::Normal(name) => Some(name.to_owned()),
        Component::ParentDir => Some("..".into()),
        _ => None,
    }));
}

/// The path of `path` without links, to keep for later. In a store it is the
/// path as it was asked for, because a link there is never followed.
pub fn real_path(path: &Path) -> io::Result<PathBuf> {
    match locate(path)? {
        Some(place) => Ok(place.store.join(place.below)),
        None => path.canonicalize(),
    }
}

fn refused(path: &Path, why: &str) -> io::Error {
    io::Error::other(format!("{} {why}", path.display()))
}

impl Place {
    /// The path from the store down.
    pub fn below(&self) -> &Path {
        &self.below
    }

    /// Open it from the folder of the store down, through no link.
    fn open(&self, flags: OFlags) -> io::Result<File> {
        let folder = OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC;
        let store = rustix::fs::open(&self.store, folder, Mode::empty())?;
        let below = match self.below.as_os_str() {
            none if none.is_empty() => Path::new("."),
            _ => &self.below,
        };
        // No wait at a pipe, and no terminal.
        let flags = flags | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOCTTY;
        let how = ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS;
        let path = || shown(&self.store.join(&self.below));
        for _ in 0..TRIES {
            match rustix::fs::openat2(&store, below, flags, Mode::empty(), how) {
                Ok(file) => return Ok(file.into()),
                Err(Errno::AGAIN | Errno::INTR) => {}
                Err(Errno::LOOP | Errno::XDEV) => {
                    return Err(refused(
                        &path(),
                        "is a link or behind one, which the shared template store must not have",
                    ));
                }
                Err(err) => return Err(err.into()),
            }
        }
        Err(refused(&path(), "changes all the time"))
    }

    fn open_file(&self, write: bool) -> io::Result<File> {
        let file = self.open(match write {
            true => OFlags::RDWR,
            false => OFlags::RDONLY,
        })?;
        if !file.metadata()?.is_file() {
            return Err(refused(&self.store.join(&self.below), "is not a file"));
        }
        Ok(file)
    }

    /// Whether it is where the overlay of a variant is:
    /// `<arch>/<name>/<version>/variants/<variant>/disk.qcow2`, and the same
    /// three last parts in a folder that an import or a pull fills.
    fn is_variant(&self) -> bool {
        let parts: Vec<_> = self.below.iter().collect();
        let in_progress = || parts[0].as_encoded_bytes().starts_with(b".");
        matches!(parts.as_slice(), [first @ .., variants, _, disk]
            if *variants == "variants" && *disk == "disk.qcow2"
                && (first.len() == 3 || !first.is_empty() && in_progress()))
    }

    /// Fail unless the image here may have `backing` (T2): a variant its
    /// base, and every other image none.
    pub fn check_backing(&self, backing: Option<&str>) -> Result<()> {
        let image = || self.store.join(&self.below).display().to_string();
        match (self.is_variant(), backing) {
            (true, Some(VARIANT_BACKING)) | (false, None) => Ok(()),
            (true, found) => Err(Error::Refused(format!(
                "the template disk {} is a variant and must have the backing file \
                 {VARIANT_BACKING}, but it has {}",
                image(),
                found.map_or("none".into(), |name| format!("{name:?}"))
            ))),
            (false, Some(found)) => Err(Error::Refused(format!(
                "the template disk {} must not have a backing file, but it has {found:?}",
                image()
            ))),
        }
    }
}

/// Open the file at `path` for reading. In a store that is a regular file
/// and behind no link.
pub fn open(path: &Path) -> io::Result<File> {
    Ok(open_image(path, false)?.0)
}

/// [`open`], with its place when it is in a store.
pub(crate) fn open_image(path: &Path, write: bool) -> io::Result<(File, Option<Place>)> {
    match locate(path)? {
        Some(place) => Ok((place.open_file(write)?, Some(place))),
        None => {
            let file = File::options().read(true).write(write).open(path)?;
            Ok((file, None))
        }
    }
}

/// Open the folder at `path`, in a store behind no link.
pub fn open_folder(path: &Path) -> io::Result<File> {
    match locate(path)? {
        Some(place) => place.open(OFlags::RDONLY | OFlags::DIRECTORY),
        None => File::options()
            .read(true)
            .custom_flags(OFlags::DIRECTORY.bits() as i32)
            .open(path),
    }
}

/// `fs::copy` through [`open`].
pub fn copy(from: &Path, to: &Path) -> io::Result<u64> {
    if locate(from)?.is_none() {
        return fs::copy(from, to);
    }
    let mut source = open(from)?;
    let mut target = File::create(to)?;
    let copied = io::copy(&mut source, &mut target)?;
    target.set_permissions(source.metadata()?.permissions())?;
    Ok(copied)
}

/// `path` for a message: below an open folder by its number, where that
/// folder is now.
pub fn shown(path: &Path) -> PathBuf {
    let Some(number) = path
        .strip_prefix(OPEN_FOLDERS)
        .ok()
        .and_then(|rest| rest.iter().next())
    else {
        return path.to_path_buf();
    };
    let folder = Path::new(OPEN_FOLDERS).join(number);
    match (fs::read_link(&folder), path.strip_prefix(&folder)) {
        (Ok(real), Ok(below)) if below.as_os_str().is_empty() => real,
        (Ok(real), Ok(below)) => real.join(below),
        _ => path.to_path_buf(),
    }
}

/// Fail unless the image at `path` and each image below it may be opened by
/// another program, which follows links and backing files by itself. That
/// program opens them again by their paths, so this is weaker than the check
/// at an open here.
pub fn check_chain(path: &Path) -> Result<()> {
    if stores().is_empty() {
        return Ok(());
    }
    let mut seen = std::collections::HashSet::new();
    let mut next = Some((path.to_path_buf(), crate::qcow2::probe_format(path)?));
    while let Some((path, format)) = next {
        if format == crate::Format::Raw {
            open(&path)?;
            break;
        }
        if !seen.insert(path.clone()) {
            break;
        }
        next = crate::qcow2::Qcow2Image::open_header(&path)?.backing_spec()?;
    }
    Ok(())
}

/// [`check_chain`] of the image at `path` alone.
pub fn check_image(path: &Path) -> Result<()> {
    if locate(path)?.is_some() && crate::qcow2::probe_format(path)? == crate::Format::Qcow2 {
        crate::qcow2::Qcow2Image::open_header(path)?.backing_spec()?;
    }
    Ok(())
}

/// `fs::read` through [`open`].
pub fn read(path: &Path) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    io::Read::read_to_end(&mut open(path)?, &mut bytes)?;
    Ok(bytes)
}

/// `fs::read_to_string` through [`open`].
pub fn read_to_string(path: &Path) -> io::Result<String> {
    io::read_to_string(open(path)?)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;
    use crate::ops::{create_linked_clone, create_qcow2, rebase_unsafe};
    use crate::{DiskImage, Format};

    const VERSION: &str = "x86_64/t/1";
    const VARIANT: &str = "x86_64/t/1/variants/a/disk.qcow2";

    /// A store with a base and a variant, and a home with a private disk.
    struct Files {
        _tmp: tempfile::TempDir,
        store: PathBuf,
        home: PathBuf,
    }

    impl Files {
        fn new() -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().canonicalize().unwrap();
            let (store, home) = (root.join("store"), root.join("home"));
            fs::create_dir_all(store.join(VARIANT).parent().unwrap()).unwrap();
            fs::create_dir(&home).unwrap();
            fs::write(home.join("secret"), vec![7; 1 << 20]).unwrap();
            protect(&store);
            let files = Self {
                _tmp: tmp,
                store,
                home,
            };
            create_qcow2(&files.base(), 1 << 20, None, None).unwrap();
            files.write_variant(VARIANT_BACKING, "qcow2");
            files
        }

        fn base(&self) -> PathBuf {
            self.store.join(VERSION).join("disk.qcow2")
        }

        fn variant(&self) -> PathBuf {
            self.store.join(VARIANT)
        }

        /// The variant as another member can write it.
        fn write_variant(&self, backing: &str, format: &str) {
            let new = self.home.join("new.qcow2");
            create_qcow2(&new, 1 << 20, Some(&self.home.join("secret")), Some("raw")).unwrap();
            rebase_unsafe(&new, backing, Some(format)).unwrap();
            fs::rename(new, self.variant()).unwrap();
        }

        fn clone_of(&self, backing: &Path) -> PathBuf {
            let clone = self.home.join("clone.qcow2");
            let _ = fs::remove_file(&clone);
            create_linked_clone(backing, &clone).unwrap();
            clone
        }
    }

    fn why<T>(result: Result<T>) -> String {
        result.err().expect("refused").to_string()
    }

    fn starts(disk: &Path) -> Result<Box<dyn DiskImage>> {
        crate::open(disk, Format::Qcow2, false)
    }

    /// T2: a variant that names a private file, before the clone.
    #[test]
    fn a_variant_that_names_a_private_file_gives_no_clone() {
        let files = Files::new();
        files.write_variant(files.home.join("secret").to_str().unwrap(), "raw");
        let clone = files.home.join("clone.qcow2");
        let said = why(create_linked_clone(&files.variant(), &clone));
        assert!(
            said.contains("must have the backing file ../../disk.qcow2"),
            "{said}"
        );
        assert!(!clone.exists());
    }

    /// T2: and after the clone, before a second start.
    #[test]
    fn a_variant_that_changes_after_the_clone_stops_the_next_start() {
        let files = Files::new();
        let clone = files.clone_of(&files.variant());
        drop(starts(&clone).unwrap());
        let secret = files.home.join("secret");
        for (backing, format) in [
            (secret.to_str().unwrap(), "raw"),
            ("../../../../../../home/secret", "raw"),
            ("./../../disk.qcow2", "qcow2"),
            ("json:{}", "qcow2"),
        ] {
            files.write_variant(backing, format);
            let said = why(starts(&clone));
            assert!(
                said.contains("must have the backing file"),
                "{backing}: {said}"
            );
        }
        files.write_variant(VARIANT_BACKING, "qcow2");
        starts(&clone).unwrap();
    }

    /// T2: the check before a program that opens the chain by itself.
    #[test]
    fn the_chain_is_checked_for_another_program() {
        let files = Files::new();
        let clone = files.clone_of(&files.variant());
        check_chain(&clone).unwrap();
        check_image(&files.variant()).unwrap();
        files.write_variant(files.home.join("secret").to_str().unwrap(), "raw");
        for said in [why(check_chain(&clone)), why(check_image(&files.variant()))] {
            assert!(said.contains("must have the backing file"), "{said}");
        }
        // One image alone says nothing about those below it.
        check_image(&clone).unwrap();
        fs::rename(files.variant(), files.home.join("away")).unwrap();
        symlink(files.home.join("secret"), files.variant()).unwrap();
        assert!(why(check_chain(&clone)).contains("is a link or behind one"));
    }

    /// T2: a base has no backing file, and none has a second data file.
    #[test]
    fn a_base_with_a_second_file_stops_the_start() {
        use std::os::unix::fs::FileExt;

        let files = Files::new();
        let clones = [
            files.clone_of(&files.base()),
            files.home.join("second.qcow2"),
        ];
        create_linked_clone(&files.variant(), &clones[1]).unwrap();
        let good = fs::read(files.base()).unwrap();
        rebase_unsafe(
            &files.base(),
            files.home.join("secret").to_str().unwrap(),
            Some("raw"),
        )
        .unwrap();
        for clone in &clones {
            let said = why(starts(clone));
            assert!(said.contains("must not have a backing file"), "{said}");
        }
        fs::write(files.base(), good).unwrap();
        for clone in &clones {
            starts(clone).unwrap();
        }
        let base = File::options().write(true).open(files.base()).unwrap();
        base.write_all_at(&4u64.to_be_bytes(), 72).unwrap();
        for clone in &clones {
            starts(clone)
                .err()
                .expect("an external data file is refused");
        }
    }

    /// T1: a link in place of a disk, and in place of each folder above it.
    #[test]
    fn a_link_in_the_store_is_not_followed() {
        let files = Files::new();
        let clone = files.clone_of(&files.variant());
        let away = files.home.join("away");
        for part in [
            "x86_64",
            "x86_64/t",
            VERSION,
            "x86_64/t/1/variants",
            "x86_64/t/1/variants/a",
            VARIANT,
            "x86_64/t/1/disk.qcow2",
        ] {
            let part = files.store.join(part);
            fs::rename(&part, &away).unwrap();
            symlink(&away, &part).unwrap();
            let said = why(starts(&clone));
            assert!(said.contains("is a link or behind one"), "{said}");
            fs::remove_file(&part).unwrap();
            fs::rename(&away, &part).unwrap();
        }
        starts(&clone).unwrap();
    }

    /// The rules hold however a path gets into the store, and the store may
    /// be a link itself (S6).
    #[test]
    fn a_path_that_leads_into_the_store_has_its_rules() {
        let files = Files::new();
        let (moved, link) = (files.home.join("1"), files.home.join("store"));
        symlink(files.store.join(VERSION), &moved).unwrap();
        symlink("../store", &link).unwrap();
        fs::remove_file(files.base()).unwrap();
        symlink(files.home.join("secret"), files.base()).unwrap();
        for path in [
            files.base(),
            moved.join("disk.qcow2"),
            link.join(VERSION).join("disk.qcow2"),
            files
                .home
                .join("../store/x86_64/./t/1/variants/../disk.qcow2"),
        ] {
            let place = locate(&path).unwrap().unwrap();
            assert_eq!(place.below(), Path::new("x86_64/t/1/disk.qcow2"));
            open(&path).unwrap_err();
        }
        for outside in [
            files.home.join("secret"),
            files.store.join("../home/secret"),
        ] {
            match locate(&outside) {
                Ok(place) => {
                    assert_eq!(place, None);
                    open(&outside).unwrap();
                }
                Err(_) => assert!(outside.starts_with(&files.store)),
            }
        }
    }

    /// What is not a regular file is refused, and a pipe does not wait.
    #[test]
    fn only_a_regular_file_is_opened() {
        let files = Files::new();
        open(&files.store.join(VERSION)).unwrap_err();
        fs::remove_file(files.base()).unwrap();
        let pipe = rustix::fs::CWD;
        rustix::fs::mkfifoat(pipe, files.base(), Mode::from_raw_mode(0o600)).unwrap();
        open(&files.base()).unwrap_err();
    }

    /// An open folder stays the same one when its path leads elsewhere.
    #[test]
    fn a_path_of_an_open_folder_stays_in_it() {
        use std::os::fd::AsRawFd;

        let files = Files::new();
        let version = files.store.join(VERSION);
        let folder = open_folder(&version).unwrap();
        fs::rename(&version, files.home.join("version")).unwrap();
        symlink(&files.home, &version).unwrap();
        let held = PathBuf::from(format!("{OPEN_FOLDERS}/{}", folder.as_raw_fd()));
        open(&held.join("disk.qcow2")).unwrap();
        assert_eq!(
            open(&held.join("secret")).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        symlink(files.home.join("secret"), files.home.join("version/link")).unwrap();
        open(&held.join("link")).unwrap_err();
        open_folder(&version).unwrap_err();
    }
}
