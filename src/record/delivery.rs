//! A client recording survives a lost mount. The encoder writes a private
//! file with its usual size limit. Only closed files are offered for retry.

use std::collections::HashSet;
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
    root: PathBuf,
}

#[derive(Serialize, Deserialize)]
struct Delivery {
    root: PathBuf,
    target: PathBuf,
    video: PathBuf,
    timeline: bool,
}

impl Capture {
    pub fn new(client: &Client, root: &Path, target: &Path) -> Result<Self> {
        let root = client
            .at_client(root)
            .context("recording needs this client's lab")?;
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
            root,
            dir,
            video,
            target: target.to_owned(),
        })
    }

    pub fn finish(self, mut done: Finished) -> Result<Finished> {
        let shown = crate::client_paths::visible(&self.target);
        let delivery = Delivery {
            root: self.root,
            video: self.video,
            target: self.target,
            timeline: done.timeline.is_some(),
        };
        // A daemon exit during the first copy must leave a retryable file.
        let dir = self.dir.keep();
        let lock = File::open(&dir)?;
        lock.try_lock()?;
        crate::durable_json::save(&dir.join(READY), &delivery)?;
        let sent = delivery.send(&dir);
        // A concurrent fork can hold another copy of the descriptor until
        // exec. Release the lock explicitly so a retry can start at once.
        lock.unlock()?;
        sent.context("recording saved on server for delivery when client returns")?;
        done.timeline = delivery.timeline.then(|| timeline_path(&shown));
        done.path = shown;
        Ok(done)
    }
}

impl Delivery {
    fn send(&self, dir: &Path) -> Result<()> {
        if self.timeline {
            publish(
                &timeline_path(&self.video),
                &timeline_path(&self.target),
                true,
            )?;
        }
        publish(&self.video, &self.target, false)?;
        fs::remove_file(dir.join(READY))?;
        fs::remove_dir_all(dir)?;
        Ok(())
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

/// Only inspect the queue beside the mount in linkd. The helper is a
/// separate process because the copy can wait on the mount (P2).
pub(crate) async fn retry_in_child(program: &Path, client: &Client) -> Result<HashSet<PathBuf>> {
    let queue = client.folder().join(QUEUE);
    if !queue.try_exists()? {
        return Ok(HashSet::new());
    }
    let mut ready = false;
    for entry in fs::read_dir(queue)? {
        if entry?.path().join(READY).try_exists()? {
            ready = true;
            break;
        }
    }
    if !ready {
        return Ok(HashSet::new());
    }
    let reply = tokio::process::Command::new(program)
        .arg("__deliver")
        .arg(client.folder())
        .current_dir("/")
        .stderr(std::process::Stdio::inherit())
        .output()
        .await?;
    ensure!(reply.status.success(), "recording delivery helper failed");
    Ok(serde_json::from_slice(&reply.stdout)?)
}

/// While a delivery is waiting the client must keep serving its lab.
pub(crate) fn retry(client: &Client) -> Result<HashSet<PathBuf>> {
    let queue = client.folder().join(QUEUE);
    let mut waiting = HashSet::new();
    if !queue.try_exists()? {
        return Ok(waiting);
    }
    for entry in fs::read_dir(queue)? {
        let dir = entry?.path();
        let ready = dir.join(READY);
        if !ready.try_exists()? {
            continue;
        }
        let lock = File::open(&dir)?;
        let delivery: Delivery = serde_json::from_slice(&fs::read(&ready)?)?;
        ensure!(
            delivery.target.starts_with(client.mount())
                && !delivery
                    .target
                    .components()
                    .any(|p| p == std::path::Component::ParentDir)
                && delivery.video.parent() == Some(dir.as_path()),
            "wrong recording path"
        );
        match lock.try_lock() {
            Err(std::fs::TryLockError::WouldBlock) => {
                waiting.insert(delivery.root);
            }
            Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
            Ok(()) => {
                if ready.try_exists()?
                    && let Err(error) = delivery.send(&dir)
                {
                    tracing::warn!("recording delivery will retry: {error:#}");
                    waiting.insert(delivery.root);
                }
                lock.unlock()?;
            }
        }
    }
    Ok(waiting)
}
