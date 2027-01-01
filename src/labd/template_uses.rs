//! The templates that the disks of a lab need, recorded before a disk is made
//! and at each start, and dropped when a destroy removed the disks
//! ([`crate::template::store::uses`]).

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};

use crate::config::host::HostConfig;
use crate::template::TemplateStore;
use crate::template::store::StoreLock;
use crate::template::store::uses::Lab;

/// A disk, and the image that it is or will be a clone of.
pub(super) type Disk = (PathBuf, PathBuf);

/// One lab, as the store is told about it.
#[derive(Clone)]
pub(super) struct TemplateUses {
    pub host: HostConfig,
    pub root: PathBuf,
    pub data: PathBuf,
}

impl TemplateUses {
    async fn with_store<T: Send + 'static>(
        &self,
        run: impl FnOnce(&TemplateStore, Lab<'_>) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let me = self.clone();
        tokio::task::spawn_blocking(move || {
            let lab = Lab {
                root: &me.root,
                data: &me.data,
            };
            run(&TemplateStore::open(&me.host)?, lab)
        })
        .await
        .context("template store task")?
    }

    /// Record what `disks` need before they are made. They are made while the
    /// lock is held.
    pub(super) async fn hold(&self, disks: Vec<Disk>) -> Result<Option<StoreLock>> {
        self.with_store(move |store, lab| store.hold_for(lab, &disks))
            .await
    }

    /// Record what disks need that are there already.
    pub(super) async fn note(&self, disks: Vec<PathBuf>) -> Result<()> {
        let disks: Vec<Disk> = disks
            .into_iter()
            .filter(|disk| disk.exists())
            .map(|disk| (disk.clone(), disk))
            .collect();
        self.with_store(move |store, lab| store.note_disks(lab, &disks))
            .await
    }

    /// A destroy removed the disks below `dir`. It is done whatever this
    /// finds: an entry that stays is corrected when the supervisor starts.
    pub(super) async fn removed(&self, dir: &Path) {
        let dir = dir.to_path_buf();
        let forgotten = self
            .with_store(move |store, _| store.forget_uses(|entry| entry.disk.starts_with(&dir)))
            .await;
        if let Err(e) = forgotten {
            tracing::warn!("cannot release the templates of removed disks: {e:#}");
        }
    }
}
