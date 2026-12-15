//! Content digest of a media source folder.
//!
//! The digest covers each entry's relative path and, for files, its length
//! and bytes. ISO digests also cover modes because Rock Ridge records them.
//! Paths are sorted for a deterministic result. Timestamps and ownership
//! are excluded (PRD §6.3).

use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};

pub(super) struct Entry {
    pub(super) rel: PathBuf,
    /// Directories have no file length.
    pub(super) file_len: Option<u64>,
}

/// Computes the sha256 content digest of `src_folder`.
///
/// Pass `include_modes` for images that preserve Unix permissions.
pub fn folder_digest(src_folder: &Path, include_modes: bool) -> Result<[u8; 32]> {
    let mut entries = source_entries(src_folder)?;
    // Keep the original bytewise ordering, including '/' between components.
    entries.sort_by(|a, b| a.rel.as_os_str().cmp(b.rel.as_os_str()));

    let mut hasher = Sha256::new();
    if include_modes {
        hasher.update(mode_bytes(src_folder)?);
    }
    for entry in &entries {
        let abs = src_folder.join(&entry.rel);
        if entry.file_len.is_none() {
            hasher.update(b"D");
            hasher.update(entry.rel.as_os_str().as_bytes());
            hasher.update([0u8]);
            if include_modes {
                hasher.update(mode_bytes(&abs)?);
            }
        } else {
            // A FIFO could replace a regular file after collection.
            let mut file = fs::File::options()
                .read(true)
                .custom_flags(nix::libc::O_NONBLOCK)
                .open(&abs)
                .with_context(|| format!("opening {} for hashing", abs.display()))?;
            let metadata = file
                .metadata()
                .with_context(|| format!("reading metadata of {}", abs.display()))?;
            ensure!(
                metadata.is_file(),
                "{} is not a regular file",
                abs.display()
            );
            hasher.update(b"F");
            hasher.update(entry.rel.as_os_str().as_bytes());
            hasher.update([0u8]);
            if include_modes {
                hasher.update(metadata.permissions().mode().to_le_bytes());
            }
            hasher.update(metadata.len().to_le_bytes());
            crate::hashing::feed(&mut file, &mut hasher)
                .with_context(|| format!("hashing contents of {}", abs.display()))?;
        }
    }
    Ok(hasher.finalize().into())
}

fn mode_bytes(path: &Path) -> Result<[u8; 4]> {
    let metadata =
        fs::metadata(path).with_context(|| format!("reading metadata of {}", path.display()))?;
    Ok(metadata.permissions().mode().to_le_bytes())
}

pub(super) fn source_entries(root: &Path) -> Result<Vec<Entry>> {
    let metadata = fs::metadata(root).with_context(|| format!("reading {}", root.display()))?;
    ensure!(
        metadata.is_dir(),
        "media source {} is not a directory",
        root.display()
    );
    let mut ancestors = vec![(metadata.dev(), metadata.ino())];
    let mut entries = Vec::new();
    collect(root, Path::new(""), &mut ancestors, &mut entries)
        .with_context(|| format!("walking media source {}", root.display()))?;
    Ok(entries)
}

fn collect(
    root: &Path,
    prefix: &Path,
    ancestors: &mut Vec<(u64, u64)>,
    out: &mut Vec<Entry>,
) -> Result<()> {
    let dir = root.join(prefix);
    for item in
        fs::read_dir(&dir).with_context(|| format!("reading directory {}", dir.display()))?
    {
        let item = item.with_context(|| format!("reading directory {}", dir.display()))?;
        let rel = prefix.join(item.file_name());
        let path = item.path();
        let metadata = fs::metadata(&path)
            .with_context(|| format!("reading metadata of {}", path.display()))?;
        let file_len = if metadata.is_dir() {
            // Follow links like the image tools, allowing sibling aliases.
            let id = (metadata.dev(), metadata.ino());
            ensure!(
                !ancestors.contains(&id),
                "directory cycle at {}",
                path.display()
            );
            ancestors.push(id);
            collect(root, &rel, ancestors, out)?;
            ancestors.pop();
            None
        } else {
            ensure!(
                metadata.is_file(),
                "{} is not a regular file",
                path.display()
            );
            Some(metadata.len())
        };
        out.push(Entry { rel, file_len });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::time::{Duration, SystemTime};

    use super::*;

    fn digest(dir: &Path) -> [u8; 32] {
        folder_digest(dir, false).expect("digest should succeed")
    }

    #[test]
    fn follows_sibling_aliases_but_rejects_ancestor_links() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("data")).unwrap();
        symlink("data", root.join("alias")).unwrap();
        digest(root);
        symlink("..", root.join("data/back")).unwrap();
        let err = folder_digest(root, false).unwrap_err();
        assert!(format!("{err:#}").contains("directory cycle"));
    }

    #[test]
    fn rejects_special_files_without_waiting_for_a_writer() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("pipe");
        nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::S_IRWXU).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(folder_digest(dir.path(), false)).unwrap());
        let err = rx
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap_err();
        assert!(format!("{err:#}").contains("not a regular file"));
    }

    #[test]
    fn rejects_links_to_devices() {
        let dir = tempfile::tempdir().unwrap();
        symlink("/dev/null", dir.path().join("device")).unwrap();
        let err = folder_digest(dir.path(), true).unwrap_err();
        assert!(format!("{err:#}").contains("not a regular file"));
    }

    #[test]
    fn hashes_original_name_and_contents_even_with_a_lossy_twin() {
        let dir = tempfile::tempdir().unwrap();
        let raw = dir.path().join(std::ffi::OsStr::from_bytes(b"file\xff"));
        fs::write(dir.path().join("file\u{fffd}"), b"other").unwrap();
        fs::write(&raw, b"first").unwrap();
        let before = digest(dir.path());
        fs::write(&raw, b"later").unwrap();
        let changed = digest(dir.path());
        assert_ne!(before, changed);
        let renamed = dir.path().join(std::ffi::OsStr::from_bytes(b"file\xfe"));
        fs::rename(raw, renamed).unwrap();
        assert_ne!(changed, digest(dir.path()));
    }

    #[test]
    fn identical_content_same_digest() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        for dir in [a.path(), b.path()] {
            fs::write(dir.join("hello.txt"), b"hi there").unwrap();
        }
        assert_eq!(digest(a.path()), digest(b.path()));
    }

    #[test]
    fn different_content_different_digest() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("hello.txt"), b"version one").unwrap();
        let before = digest(dir.path());
        fs::write(dir.path().join("hello.txt"), b"version two").unwrap();
        assert_ne!(before, digest(dir.path()));
    }

    #[test]
    fn renamed_file_different_digest() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("old.txt"), b"same bytes").unwrap();
        let before = digest(dir.path());
        fs::rename(dir.path().join("old.txt"), dir.path().join("new.txt")).unwrap();
        assert_ne!(before, digest(dir.path()));
    }

    #[test]
    fn touched_mtime_same_digest() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("stable.txt");
        fs::write(&file, b"unchanging").unwrap();
        let before = digest(dir.path());

        let handle = fs::File::options().write(true).open(&file).unwrap();
        handle
            .set_modified(SystemTime::now() + Duration::from_secs(3600))
            .unwrap();
        drop(handle);

        assert_eq!(before, digest(dir.path()));
    }

    #[test]
    fn nested_dirs_affect_digest() {
        let flat = tempfile::tempdir().unwrap();
        fs::write(flat.path().join("payload.txt"), b"cargo").unwrap();

        let nested = tempfile::tempdir().unwrap();
        fs::create_dir_all(nested.path().join("a/b")).unwrap();
        fs::write(nested.path().join("a/b/payload.txt"), b"cargo").unwrap();

        assert_ne!(digest(flat.path()), digest(nested.path()));

        // And a second nested tree with the same shape matches.
        let nested2 = tempfile::tempdir().unwrap();
        fs::create_dir_all(nested2.path().join("a/b")).unwrap();
        fs::write(nested2.path().join("a/b/payload.txt"), b"cargo").unwrap();
        assert_eq!(digest(nested.path()), digest(nested2.path()));
    }

    #[test]
    fn non_directory_source_errors() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("not-a-dir");
        fs::write(&file, b"x").unwrap();
        assert!(folder_digest(&file, false).is_err());
    }
}
