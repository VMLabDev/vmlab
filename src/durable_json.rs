//! Durable JSON snapshots for daemon state.

use std::fs::File;
use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result};
use serde::Serialize;

pub(crate) fn save(path: &Path, value: &impl Serialize) -> Result<()> {
    save_with_sync(path, value, File::sync_all)
        .with_context(|| format!("saving {}", path.display()))
}

/// A failed file sync leaves the old snapshot intact. A failed directory
/// sync means the new snapshot is visible but may not survive power loss.
pub(crate) fn save_with_sync(
    path: &Path,
    value: &impl Serialize,
    sync: impl Fn(&File) -> std::io::Result<()>,
) -> Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("{} has no parent directory", path.display()))?;
    let dir = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };
    ensure_directory(dir)?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)
        .with_context(|| format!("creating temporary file in {}", dir.display()))?;
    temp.write_all(&serde_json::to_vec_pretty(value)?)
        .with_context(|| format!("writing {}", path.display()))?;
    sync(temp.as_file()).with_context(|| format!("flushing {}", path.display()))?;
    temp.persist(path)
        .with_context(|| format!("replacing {}", path.display()))?;
    File::open(dir)
        .and_then(|file| sync(&file))
        .with_context(|| format!("flushing {}", dir.display()))
}

/// A first save must also persist the directory's own name.
pub(crate) fn ensure_directory(dir: &Path) -> Result<()> {
    if dir.as_os_str().is_empty() || dir.is_dir() {
        return Ok(());
    }
    let parent = dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    ensure_directory(parent)?;
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    File::open(parent)
        .and_then(|file| file.sync_all())
        .with_context(|| format!("flushing {}", parent.display()))
}
