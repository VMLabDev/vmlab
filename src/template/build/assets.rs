//! Local inputs of the requested build (§6.1). Check the declaration before
//! merging in store paths, which legitimately live outside the template root.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, ensure};

use crate::client_paths::canonicalize;

use super::{ArtefactSource, BuildSpec, TemplateDef, TemplateSource, TemplateVariantDef};

pub(crate) async fn check(
    def: &TemplateDef,
    root: &Path,
    build_base: bool,
    variants: &[&TemplateVariantDef],
) -> Result<()> {
    let mut folders = Vec::new();
    if build_base {
        // The restore image of macOS may lie anywhere (TB15 of phase
        // macos-m1): the build takes only the image that its manifest names,
        // so a template cannot read another file of the user by it.
        if crate::config::model::is_macos_m1(def.board, def.profile.as_deref()) {
            if let TemplateSource::Image(ArtefactSource::Path { path, .. }) = &def.source {
                let full = root.join(path);
                ensure!(
                    full.is_file(),
                    "source path {} must be a file",
                    full.display()
                );
            }
        } else if let TemplateSource::Iso(ArtefactSource::Path { path, .. })
        | TemplateSource::Qcow2(ArtefactSource::Path { path, .. })
        | TemplateSource::Image(ArtefactSource::Path { path, .. }) = &def.source
        {
            file(root, "source path", path)?;
        }
        if let Some(path) = &def.secure_boot_vars {
            file(root, "secure_boot_vars", path)?;
        }
        if let Some(path) = &def.m1n1 {
            file(root, "m1n1", path)?;
        }
        if let Some(path) = &def.boot_logo {
            file(root, "boot_logo", path)?;
        }
        check_steps(root, BuildSpec::base(def), &mut folders)?;
        if let Some(path) = super::base_first_boot(def) {
            file(root, "first_boot", path)?;
        }
    }
    for v in variants {
        if let Some(path) = v.first_boot.as_ref().or(def.first_boot.as_ref()) {
            file(root, "first_boot", path)?;
        }
        check_steps(root, BuildSpec::variant(def, v, None), &mut folders)?;
    }
    if !folders.is_empty() {
        let root = canonicalize(root)?;
        tokio::task::spawn_blocking(move || check_folders(&root, folders)).await??;
    }
    Ok(())
}

fn check_steps(root: &Path, spec: BuildSpec<'_>, folders: &mut Vec<PathBuf>) -> Result<()> {
    for disk in spec.extra_disks {
        if let Some(path) = &disk.from {
            folders.push(resolve(root, "disk from", path)?);
        }
    }
    for media in spec.media {
        folders.push(resolve(root, "media from", &media.from)?);
    }
    for p in spec.playbooks {
        folders.push(resolve(root, "playbook", &p.path)?);
    }
    for p in spec.provisions {
        file(root, "provision", &p.script)?;
    }
    Ok(())
}

pub(crate) fn file(root: &Path, field: &str, path: &Path) -> Result<PathBuf> {
    let full = resolve(root, field, path)?;
    ensure!(full.is_file(), "{field} {} must be a file", path.display());
    Ok(full)
}

fn resolve(root: &Path, field: &str, path: &Path) -> Result<PathBuf> {
    ensure!(
        path.is_relative() && !path.components().any(|c| c == Component::ParentDir),
        "{field} {} must be relative to the template root without '..'",
        path.display()
    );
    let full = root.join(path);
    let target = canonicalize(&full).with_context(|| {
        let hint = if matches!(field, "first_boot" | "provision") {
            crate::scripting::files::rename_hint(&full)
        } else {
            String::new()
        };
        format!("resolving {field} {}{hint}", full.display())
    })?;
    ensure!(
        target.starts_with(canonicalize(root)?),
        "{field} {} resolves outside the template root",
        path.display()
    );
    Ok(target)
}

// Media follows links. Check targets before descending, including links to
// other directories inside the root, without repeatedly visiting aliases.
fn check_folders(root: &Path, mut folders: Vec<PathBuf>) -> Result<()> {
    let mut seen = HashSet::new();
    while let Some(dir) = folders.pop() {
        if !seen.insert(dir.clone()) {
            continue;
        }
        for entry in
            std::fs::read_dir(&dir).with_context(|| format!("reading {}", dir.display()))?
        {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_symlink() {
                let path = entry.path();
                let target =
                    canonicalize(&path).with_context(|| format!("resolving {}", path.display()))?;
                ensure!(
                    target.starts_with(root),
                    "{} resolves outside the template root",
                    path.display()
                );
                if target.is_dir() {
                    folders.push(target);
                }
            } else if kind.is_dir() {
                folders.push(entry.path());
            }
        }
    }
    Ok(())
}
