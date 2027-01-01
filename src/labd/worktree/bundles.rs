//! Store half of D7. Keep the lock and undo list together, including
//! while a blocking worker owns the import.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};

use crate::freeze::base::{Backing, BaseManifest, check};
use crate::template::TemplateMeta;
use crate::template::store::uses::Lab;
use crate::template::store::{StoreLock, TemplateStore, TemplateVersion};

pub(super) struct Versions {
    store: TemplateStore,
    held: StoreLock,
    added: Vec<TemplateMeta>,
}

impl Versions {
    pub(super) fn new(store: TemplateStore, bundled: bool) -> Result<Self> {
        let held = if bundled {
            store.lock_exclusive()?
        } else {
            store.lock_for_clone()?
        };
        Ok(Self {
            store,
            held,
            added: Vec::new(),
        })
    }

    pub(super) fn installed(
        &self,
        arch: &str,
        name: &str,
        version: &str,
    ) -> Result<Option<TemplateVersion>> {
        self.store.installed_held(&self.held, arch, name, version)
    }

    /// Record that disks of `lab` are about to be made on these versions.
    pub(super) fn record(&self, lab: Lab<'_>, disks: &[(PathBuf, PathBuf)]) -> Result<()> {
        self.store.record_held(&self.held, lab, disks)
    }

    pub(super) fn install(mut self, dir: &Path, base: &BaseManifest) -> Result<Self> {
        for (file, reference) in base.bundles() {
            let path = dir.join(file);
            let added = self
                .store
                .import_held(&self.held, &path, |meta| verify(base, reference, meta))?;
            if let Some(meta) = added {
                self.added.push(meta);
            }
            std::fs::remove_file(path)?;
        }
        Ok(self)
    }

    pub(super) fn commit(mut self) {
        self.added.clear();
    }
}

impl Drop for Versions {
    fn drop(&mut self) {
        for meta in self.added.iter().rev() {
            let removed = self.store.remove_held(
                &self.held,
                &meta.arch,
                &meta.name,
                &meta.version,
                None,
                false,
                &|_| None,
            );
            if removed.is_err() {
                tracing::warn!("could not roll back a bundled template install");
            }
        }
    }
}

fn verify(base: &BaseManifest, reference: &str, meta: &TemplateMeta) -> Result<()> {
    ensure!(
        format!("{}/{}@{}", meta.arch, meta.name, meta.version) == reference,
        "bundled template identity mismatch for {reference}"
    );
    for machine in &base.machines {
        let Backing::Template(t) = &machine.backing else {
            continue;
        };
        if t.reference != reference {
            continue;
        }
        let mut disks = vec![meta.sha256.clone().context("missing template digest")?];
        if let Some(label) = &t.variant {
            let variant = meta
                .variants
                .iter()
                .find(|v| v.name == *label)
                .context("missing bundled variant")?;
            disks.push(variant.sha256.clone());
        }
        ensure!(
            check::same_disks(&t.disks, &disks),
            "K5: bundled template disks differ for {reference}"
        );
    }
    Ok(())
}
