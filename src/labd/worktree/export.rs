//! D1–D6 of the worktree base design. Read the committed generation, never
//! the live machine set (the lab file may have changed since the freeze).

use std::collections::BTreeMap;
use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, ensure};
use serde_json::{Value, json};

use super::LabRuntime;
use crate::freeze::base::{
    self, Backing, BaseDisk, BaseMachine, BaseManifest, CONTAINER_DISK, ImageBacking, MachineKind,
    TemplateBacking, VM_PRIMARY_DISK,
};
use crate::freeze::{self, MACHINE_STATE_FILE, VOLUMES_DIR, WorktreeConfig};
use crate::labd::state::MachineState;
use crate::proto::CommandError;
use crate::template::{TemplateStore, qimg, store};

mod archive;
#[cfg(test)]
mod tests;

const WARNING: &str = "This archive holds the guests' disks and their secrets. \
                       Transport it like a disk of the lab.";

impl LabRuntime {
    /// Return the archive handling warning with every successful export.
    pub async fn worktree_export(
        self: &Arc<Self>,
        archive: PathBuf,
        with_templates: bool,
    ) -> Result<Value> {
        let lab = Arc::clone(self);
        tokio::task::spawn_blocking(move || {
            // Keep the guard in the worker even if the requester disconnects.
            let _working = lab.working("a worktree export");
            let _layout = lab.freeze_delete.blocking_read();
            let config = selected(&lab.root, &lab.lab_local)?;
            let declared = crate::config::load_lab_root(&lab.root)
                .map_err(|_| anyhow!("cannot read the declared lab name from vmlab.wcl"))?;
            let store = TemplateStore::open(&lab.host_cfg)?;
            let _store = store.lock_for_clone()?;
            let plan = Plan::read(&lab.lab_local, config, declared.lab.name, &store)?;
            plan.write(
                &archive,
                commit(&lab.root),
                with_templates.then_some(&store),
            )?;
            Ok(json!({"warnings": [WARNING]}))
        })
        .await?
    }
}

fn selected(root: &Path, local: &Path) -> Result<WorktreeConfig> {
    if freeze::main_lab_root(root).is_some() {
        return Err(CommandError::conflict(
            "this lab is in a linked git worktree. Export from the main checkout",
        )
        .into());
    }
    WorktreeConfig::load(local)?.ok_or_else(|| {
        CommandError::conflict(
            "this lab is not frozen. Run `vmlab worktree freeze <snapshot>` first",
        )
        .into()
    })
}

fn commit(root: &Path) -> Option<String> {
    let output = std::process::Command::new("git")
        .current_dir(root)
        .args(["rev-parse", "--verify", "HEAD"])
        .output()
        .ok()?;
    let id = std::str::from_utf8(&output.stdout).ok()?.trim();
    (output.status.success()
        && matches!(id.len(), 40 | 64)
        && id.bytes().all(|b| b.is_ascii_hexdigit()))
    .then(|| id.to_owned())
}

struct Plan {
    freeze_root: PathBuf,
    manifest: BaseManifest,
    entries: BTreeMap<String, Source>,
}

enum Source {
    Disk(PathBuf, Option<PathBuf>),
    Record(Vec<u8>),
    File(PathBuf),
    Directory,
}

fn children(dir: &Path) -> Result<BTreeMap<String, PathBuf>> {
    fs::read_dir(dir)?
        .map(|entry| {
            let entry = entry?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| anyhow!("non-UTF-8 frozen name"))?;
            base::archive_path(&name).map_err(anyhow::Error::msg)?;
            Ok((name, entry.path()))
        })
        .collect()
}

fn regular(path: &Path) -> Result<()> {
    ensure!(
        path.symlink_metadata()?.is_file(),
        "expected a regular frozen file"
    );
    Ok(())
}

impl Plan {
    fn read(
        local: &Path,
        config: WorktreeConfig,
        lab: String,
        store: &TemplateStore,
    ) -> Result<Self> {
        let generation = freeze::generation_dir(local, config.generation);
        ensure!(
            generation.symlink_metadata()?.is_dir(),
            "missing frozen generation"
        );
        let mut plan = Self {
            freeze_root: freeze::freeze_root(local).canonicalize()?,
            manifest: BaseManifest {
                format: base::FORMAT,
                vmlab: crate::version::BUILD.into(),
                created: chrono::Utc::now(),
                lab,
                commit: None,
                snapshot: config.snapshot,
                unpacked_bytes: 0,
                with_templates: false,
                machines: Vec::new(),
                volumes: Vec::new(),
            },
            entries: BTreeMap::new(),
        };
        let mut hashes = BTreeMap::new();
        for (name, dir) in children(&generation)? {
            ensure!(
                dir.symlink_metadata()?.is_dir(),
                "expected a frozen directory"
            );
            if name == VOLUMES_DIR {
                for (volume, path) in children(&dir)? {
                    ensure!(
                        path.symlink_metadata()?.is_dir(),
                        "expected a volume directory"
                    );
                    plan.carry(format!("{name}/{volume}"), path)?;
                    plan.manifest.volumes.push(volume);
                }
            } else {
                let machine = plan
                    .machine(&name, &dir, store, &mut hashes)
                    .with_context(|| format!("cannot export frozen machine {name}"))?;
                plan.manifest.machines.push(machine);
            }
        }
        plan.manifest.validate().map_err(anyhow::Error::msg)?;
        Ok(plan)
    }

    fn carry(&mut self, name: String, path: PathBuf) -> Result<()> {
        base::archive_path(&name).map_err(anyhow::Error::msg)?;
        if path.symlink_metadata()?.is_dir() {
            self.entries.insert(name.clone(), Source::Directory);
            for (child, path) in children(&path)? {
                self.carry(format!("{name}/{child}"), path)?;
            }
        } else {
            regular(&path)?;
            self.entries.insert(name, Source::File(path));
        }
        Ok(())
    }

    fn machine(
        &mut self,
        name: &str,
        dir: &Path,
        store: &TemplateStore,
        hashes: &mut BTreeMap<PathBuf, String>,
    ) -> Result<BaseMachine> {
        let files = children(dir)?;
        let state = dir.join(MACHINE_STATE_FILE);
        regular(&state)?;
        let record: MachineState = serde_json::from_slice(&fs::read(state)?)
            .map_err(|_| anyhow!("invalid frozen state.json"))?;
        let record =
            base::reduced_record(&record, &self.manifest.snapshot).map_err(anyhow::Error::msg)?;
        self.entries.insert(
            format!("{name}/{MACHINE_STATE_FILE}"),
            Source::Record(serde_json::to_vec(&record)?),
        );
        for file in freeze::plan::CARRIED {
            // A key is never exported, nor what the user gave for the SEP.
            if !matches!(
                file,
                "tsc-hz" | freeze::plan::SEP_STATE | freeze::plan::SEP_SESSION
            ) && let Some(path) = files.get(file)
            {
                self.carry(format!("{name}/{file}"), path.clone())?;
            }
        }
        let container = files.contains_key(CONTAINER_DISK);
        let primary = if container {
            CONTAINER_DISK
        } else {
            VM_PRIMARY_DISK
        };
        let mut disks = Vec::new();
        let mut resolved = None;
        let extra = files.keys().filter(|f| base::extra_disk_name(f).is_some());
        for disk in std::iter::once(primary).chain(extra.map(String::as_str)) {
            let path = dir.join(disk);
            regular(&path)?;
            let info = qimg::tool().image_info(&path)?;
            let backing = chain_end(&self.freeze_root, &path, info.full_backing_file)?;
            if disk == VM_PRIMARY_DISK {
                let path = backing
                    .as_deref()
                    .context("format 1 cannot export a scratch VM without a template")?;
                resolved = Some(identity(store, path, hashes)?);
            } else {
                ensure!(backing.is_none(), "unexpected backing on standalone disk");
            }
            disks.push(BaseDisk {
                name: disk.into(),
                virtual_size: info.virtual_size,
            });
            self.entries
                .insert(format!("{name}/{disk}"), Source::Disk(path, backing));
        }
        let (kind, arch, source, backing) = if container {
            ensure!(
                !files.contains_key(VM_PRIMARY_DISK),
                "ambiguous primary disk"
            );
            let digest = record.image_digest.context("missing frozen image digest")?;
            (
                MachineKind::Container,
                std::env::consts::ARCH.into(),
                record.image_ref.context("missing frozen image reference")?,
                Backing::Image(ImageBacking { digest }),
            )
        } else {
            let (arch, identity) = resolved.context("missing VM template")?;
            regular(&dir.join("clone-source"))?;
            let source = fs::read_to_string(dir.join("clone-source"))?;
            (
                MachineKind::Vm,
                arch,
                source.trim().into(),
                Backing::Template(identity),
            )
        };
        Ok(BaseMachine {
            name: name.into(),
            kind,
            arch,
            source,
            disks,
            backing,
        })
    }

    fn write(
        mut self,
        out: &Path,
        commit: Option<String>,
        templates: Option<&TemplateStore>,
    ) -> Result<()> {
        ensure!(out.is_absolute(), "export needs an absolute archive path");
        let parent = out
            .parent()
            .context("missing archive directory")?
            .canonicalize()?;
        ensure!(
            !parent.starts_with(&self.freeze_root),
            "cannot write inside the freeze"
        );
        ensure!(!out.try_exists()?, "archive already exists");
        self.manifest.commit = commit;
        let stage = tempfile::Builder::new()
            .permissions(Permissions::from_mode(0o700))
            .tempdir_in(parent)?;
        for (name, source) in &mut self.entries {
            if let Source::Disk(path, template) = source {
                let dest = stage.path().join(name);
                fs::create_dir_all(dest.parent().expect("machine directory"))?;
                qimg::tool().collapse_frozen(path, template.as_deref(), &dest)?;
                *source = Source::File(dest);
            }
        }
        if let Some(store) = templates {
            self.manifest.with_templates = true;
            for (file, reference) in self.manifest.bundles() {
                let path = stage.path().join(&file);
                let (arch, rest) = reference.split_once('/').context("missing arch")?;
                let (name, version) = rest.split_once('@').context("missing version")?;
                store.export_held(arch, name, version, &path)?;
                self.entries.insert(file, Source::File(path));
            }
        }
        let file = tempfile::NamedTempFile::new_in(stage.path())?;
        file.as_file()
            .set_permissions(Permissions::from_mode(0o600))?;
        archive::write(self, file.as_file())?;
        file.as_file().sync_all()?;
        file.persist_noclobber(out)?;
        Ok(())
    }
}

/// Follow only earlier generations of this machine's same disk. The first
/// path outside the freeze must be a store disk, checked by identity().
fn chain_end(root: &Path, path: &Path, mut backing: Option<PathBuf>) -> Result<Option<PathBuf>> {
    let mut generation =
        freeze::inspect::generation_of(path, root).context("invalid generation")?;
    let machine = path
        .parent()
        .and_then(Path::file_name)
        .context("missing frozen machine")?;
    let disk = path.file_name().context("missing frozen disk")?;
    while let Some(next) = backing {
        let next = next.canonicalize()?;
        if !next.starts_with(root) {
            return Ok(Some(next));
        }
        let older =
            freeze::inspect::generation_of(&next, root).context("invalid frozen backing")?;
        ensure!(
            older < generation && next == root.join(older.to_string()).join(machine).join(disk),
            "unexpected frozen backing"
        );
        generation = older;
        backing = qimg::tool().image_info(&next)?.full_backing_file;
    }
    Ok(None)
}

fn identity(
    store: &TemplateStore,
    path: &Path,
    hashes: &mut BTreeMap<PathBuf, String>,
) -> Result<(String, TemplateBacking)> {
    let root = store
        .roots()
        .into_iter()
        .filter_map(|root| root.canonicalize().ok())
        .find(|root| path.starts_with(root))
        .context("backing is outside the template store")?;
    let parts = path
        .strip_prefix(&root)?
        .iter()
        .map(|p| p.to_str().context("invalid template path"))
        .collect::<Result<Vec<_>>>()?;
    let (arch, name, version, variant) = match parts.as_slice() {
        [a, n, v, store::DISK_FILE] => (*a, *n, *v, None),
        [a, n, v, "variants", label, store::DISK_FILE] => (*a, *n, *v, Some(*label)),
        _ => anyhow::bail!("unrecognised template disk"),
    };
    let dir = root.join(arch).join(name).join(version);
    let meta =
        store::read_meta(&dir).map_err(|_| anyhow!("cannot read backing template metadata"))?;
    store::apple_derived_refusal(&dir, &meta, "export")?;
    ensure!(
        meta.arch == arch && meta.name == name && meta.version == version,
        "template identity mismatch"
    );
    let base = dir.join(store::DISK_FILE);
    store::verify_base(&base)?;
    let mut chain = vec![base];
    if let Some(label) = variant {
        ensure!(
            meta.variants.iter().any(|v| v.name == label)
                && store::qcow2_backing_file(path)?.as_deref() == Some(store::VARIANT_BACKING),
            "invalid template variant"
        );
        chain.push(path.to_owned());
    }
    let mut disks = Vec::new();
    for disk in chain {
        if !hashes.contains_key(&disk) {
            hashes.insert(disk.clone(), store::sha256_file(&disk)?);
        }
        disks.push(hashes[&disk].clone());
    }
    Ok((
        arch.into(),
        TemplateBacking {
            reference: format!("{arch}/{name}@{version}"),
            variant: variant.map(str::to_owned),
            disks,
        },
    ))
}
