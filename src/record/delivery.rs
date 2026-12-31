//! A client recording survives a lost mount. The encoder writes a private
//! file with its usual size limit. Only closed files are offered for retry.

use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};

use super::{Finished, timeline_path};
use crate::client_paths::Client;

const QUEUE: &str = "recordings";
const READY: &str = "ready.json";

pub(crate) struct Capture {
    dir: tempfile::TempDir,
    pub video: PathBuf,
    target: PathBuf,
}

#[derive(Serialize, Deserialize)]
struct Delivery {
    target: PathBuf,
    video: PathBuf,
    timeline: bool,
}

impl Capture {
    pub fn new(client: &Client, target: &Path) -> Result<Self> {
        ensure!(
            target.starts_with(client.mount()),
            "recording needs a destination on this client"
        );
        // Reject an inaccessible folder before starting the encoder.
        let parent = target.parent().context("missing recording folder")?;
        fs::create_dir_all(parent)?;
        tempfile::NamedTempFile::new_in(parent)?.close()?;
        if target.exists() {
            ensure!(target.is_file(), "recording destination must be a file");
            File::options().write(true).open(target)?;
        }
        let queue = client.folder().join(QUEUE);
        fs::create_dir_all(&queue)?;
        let dir = tempfile::tempdir_in(queue)?;
        let video = dir
            .path()
            .join("video")
            .with_extension(target.extension().context("missing recording extension")?);
        Ok(Self {
            dir,
            video,
            target: target.to_owned(),
        })
    }

    pub fn finish(self, mut done: Finished, shown: PathBuf) -> Result<Finished> {
        let delivery = Delivery {
            video: self.video,
            target: self.target,
            timeline: done.timeline.is_some(),
        };
        if let Err(error) = delivery.send() {
            let dir = self.dir.keep();
            crate::durable_json::save(&dir.join(READY), &delivery)?;
            return Err(error.context("recording saved on server for delivery when client returns"));
        }
        done.timeline = delivery.timeline.then(|| timeline_path(&shown));
        done.path = shown;
        Ok(done)
    }
}

impl Delivery {
    fn send(&self) -> Result<()> {
        if self.timeline {
            publish(
                &timeline_path(&self.video),
                &timeline_path(&self.target),
                true,
            )?;
        }
        publish(&self.video, &self.target, false)
    }
}

/// Check the last write through the mount before publishing the new name.
fn publish(source: &Path, target: &Path, private: bool) -> Result<()> {
    let parent = target.parent().context("missing recording folder")?;
    let mut temp = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(if private {
            0o600
        } else {
            0o666
        }))
        .tempfile_in(parent)?;
    if !private && let Ok(existing) = target.metadata() {
        temp.as_file().set_permissions(existing.permissions())?;
    }
    std::io::copy(&mut File::open(source)?, &mut temp)?;
    temp.as_file().sync_all()?;
    temp.persist(target)?;
    Ok(())
}

/// Called from linkd's idle check, also after a daemon restart. While a
/// delivery is waiting the client must keep serving its files.
pub(crate) fn retry(client: &Client) -> Result<bool> {
    let queue = client.folder().join(QUEUE);
    if !queue.try_exists()? {
        return Ok(false);
    }
    let lock = File::open(&queue)?;
    if lock.try_lock().is_err() {
        return Ok(true);
    }
    let mut waiting = false;
    for entry in fs::read_dir(queue)? {
        let dir = entry?.path();
        let ready = dir.join(READY);
        if !ready.try_exists()? {
            continue;
        }
        let delivery: Delivery = serde_json::from_slice(&fs::read(&ready)?)?;
        ensure!(delivery.target.starts_with(client.mount()), "wrong client");
        match delivery.send() {
            Ok(()) => {
                fs::remove_file(ready)?;
                fs::remove_dir_all(dir)?;
            }
            Err(error) => {
                tracing::warn!("recording delivery will retry: {error:#}");
                waiting = true;
            }
        }
    }
    Ok(waiting)
}
