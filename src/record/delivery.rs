//! A client recording survives a lost mount. The encoder writes a private
//! file with its usual size limit. Only closed files are offered for retry.

use std::collections::HashSet;
use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};

use super::{Finished, timeline_path};
use crate::client_paths::Client;

const QUEUE: &str = "recordings";
const READY: &str = "ready.json";
const MAX_CAPTURES: usize = 8;
const ABANDONED: Duration = Duration::from_secs(24 * 60 * 60);

pub(crate) struct Capture {
    dir: tempfile::TempDir,
    lock: File,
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
        // Serialize admission across lab daemons of this client. Every slot
        // reserves one encoder's full video allowance until delivery.
        let admission = File::open(&queue)?;
        admission.lock()?;
        reap_abandoned(&queue)?;
        ensure!(
            fs::read_dir(&queue)?.count() < MAX_CAPTURES,
            "this client's recording queue is full ({MAX_CAPTURES} recordings). Finish a recording or reconnect the client to deliver pending files"
        );
        let dir = tempfile::tempdir_in(&queue)?;
        let lock = File::open(dir.path())?;
        lock.try_lock()?;
        admission.unlock()?;
        let video = dir
            .path()
            .join("video")
            .with_extension(target.extension().context("missing recording extension")?);
        Ok(Self {
            lock,
            root,
            dir,
            video,
            target: target.to_owned(),
        })
    }

    pub fn finish(self, mut done: Finished) -> Result<Finished> {
        let shown = crate::client_paths::visible(&self.target);
        self.deliver(done.timeline.is_some())?;
        done.timeline = done.timeline.map(|_| timeline_path(&shown));
        done.path = shown;
        Ok(done)
    }

    /// A failed encoder can still leave playable fragments. Give them a
    /// distinct name so they cannot replace the last completed recording.
    pub fn failed(mut self, error: anyhow::Error) -> anyhow::Error {
        if !self.video.metadata().is_ok_and(|meta| meta.len() > 0) {
            return error;
        }
        let suffix = self
            .dir
            .path()
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let ext = self.video.extension().unwrap_or_default().to_string_lossy();
        self.target.set_extension(format!("partial{suffix}.{ext}"));
        let shown = crate::client_paths::visible(&self.target);
        match self.deliver(false) {
            Ok(()) => error.context(format!("partial recording saved to {}", shown.display())),
            Err(why) => error.context(format!(
                "partial recording for {}: {why:#}",
                shown.display()
            )),
        }
    }

    fn deliver(self, timeline: bool) -> Result<()> {
        let delivery = Delivery {
            root: self.root,
            video: self.video,
            target: self.target,
            timeline,
        };
        // A daemon exit during the first copy must leave a retryable file.
        let dir = self.dir.keep();
        crate::durable_json::save(&dir.join(READY), &delivery)?;
        let sent = delivery.send(&dir);
        // A concurrent fork can hold another copy of the descriptor until
        // exec. Release the lock explicitly so a retry can start at once.
        self.lock.unlock()?;
        sent.context("recording saved on server for delivery when client returns")
    }
}

/// The directory lock spans recording, manifest creation and delivery.
/// A readable, complete delivery never expires, even if the client stays away.
fn reap_abandoned(queue: &Path) -> Result<()> {
    for entry in fs::read_dir(queue)? {
        let entry = entry?;
        let dir = entry.path();
        if !entry.file_name().as_encoded_bytes().starts_with(b".tmp")
            || !entry.file_type()?.is_dir()
            || !entry
                .metadata()?
                .modified()?
                .elapsed()
                .is_ok_and(|age| age >= ABANDONED)
        {
            continue;
        }
        let lock = File::open(&dir)?;
        if lock.try_lock().is_err() {
            continue;
        }
        let ready = dir.join(READY);
        if ready.try_exists()? {
            // A read error may be temporary. Only discard known bad data.
            let Ok(bytes) = fs::read(&ready) else {
                continue;
            };
            if serde_json::from_slice::<Delivery>(&bytes).is_ok()
                || !ready
                    .metadata()?
                    .modified()?
                    .elapsed()
                    .is_ok_and(|age| age >= ABANDONED)
            {
                continue;
            }
            fs::remove_dir_all(&dir)?;
            tracing::warn!(path = %dir.display(), "expired recording with damaged ready.json");
        } else {
            fs::remove_dir_all(dir)?;
        }
    }
    Ok(())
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
    if fs::read_dir(queue)?.next().is_none() {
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
    if let Err(error) = reap_abandoned(&queue) {
        tracing::warn!("cannot clean recording queue: {error:#}");
    }
    for entry in fs::read_dir(queue)? {
        let dir = match entry {
            Ok(entry) => entry.path(),
            Err(error) => {
                tracing::warn!("cannot read recording entry: {error}");
                continue;
            }
        };
        if let Err(error) = retry_one(client, &dir, &mut waiting) {
            tracing::warn!("skipping recording {}: {error:#}", dir.display());
        }
    }
    Ok(waiting)
}

fn retry_one(client: &Client, dir: &Path, waiting: &mut HashSet<PathBuf>) -> Result<()> {
    let ready = dir.join(READY);
    if !ready.try_exists()? {
        return Ok(());
    }
    let lock = File::open(dir)?;
    let delivery: Delivery = serde_json::from_slice(&fs::read(&ready)?)?;
    ensure!(
        delivery.target.starts_with(client.mount())
            && !delivery
                .target
                .components()
                .any(|p| p == std::path::Component::ParentDir)
            && delivery.video.parent() == Some(dir),
        "wrong recording path"
    );
    match lock.try_lock() {
        Err(std::fs::TryLockError::WouldBlock) => {
            waiting.insert(delivery.root);
        }
        Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
        Ok(()) => {
            if ready.try_exists()?
                && let Err(error) = delivery.send(dir)
            {
                tracing::warn!("recording delivery will retry: {error:#}");
                waiting.insert(delivery.root);
            }
            lock.unlock()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damaged_manifest_expires_after_a_day() {
        let queue = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir_in(queue.path()).unwrap();
        let ready = dir.path().join(READY);
        fs::write(&ready, b"{").unwrap();
        reap_abandoned(queue.path()).unwrap();
        assert!(ready.exists());
        let old = std::time::SystemTime::now() - ABANDONED;
        let lock = File::open(dir.path()).unwrap();
        lock.lock().unwrap();
        File::open(&ready).unwrap().set_modified(old).unwrap();
        lock.set_modified(old).unwrap();
        reap_abandoned(queue.path()).unwrap();
        assert!(ready.exists());
        lock.unlock().unwrap();
        reap_abandoned(queue.path()).unwrap();
        assert!(!dir.path().exists());
    }

    #[test]
    fn a_full_queue_refuses_starts_and_only_abandoned_staging_expires() {
        let state = tempfile::tempdir().unwrap();
        let client = Client::new(state.path().to_owned());
        let root = client.mount().join("lab");
        let start = || Capture::new(&client, &root, &root.join("clip.mp4"));
        let live: Vec<_> = (0..MAX_CAPTURES).map(|_| start().unwrap()).collect();
        let queue = client.folder().join(QUEUE);
        let old = std::time::SystemTime::now() - ABANDONED - Duration::from_secs(10);
        live[0].lock.set_modified(old).unwrap();
        assert!(start().is_err());
        assert!(live[0].dir.path().exists());
        drop(live);

        let abandoned = tempfile::tempdir_in(&queue).unwrap().keep();
        let pending = tempfile::tempdir_in(&queue).unwrap();
        let delivery = Delivery {
            root: root.clone(),
            target: root.join("clip.mp4"),
            video: pending.path().join("clip.mp4"),
            timeline: false,
        };
        let ready = pending.path().join(READY);
        fs::write(&ready, serde_json::to_vec(&delivery).unwrap()).unwrap();
        File::open(ready).unwrap().set_modified(old).unwrap();
        for path in [abandoned.as_path(), pending.path()] {
            File::open(path).unwrap().set_modified(old).unwrap();
        }
        reap_abandoned(&queue).unwrap();
        assert!(!abandoned.exists());
        assert!(pending.path().exists());
        assert!(start().is_ok());
    }

    #[test]
    fn encoder_failure_delivers_fragments_separately() {
        let state = tempfile::tempdir().unwrap();
        let client = Client::new(state.path().to_owned());
        let root = client.mount().join("lab");
        let target = root.join("demo.mp4");
        let capture = Capture::new(&client, &root, &target).unwrap();
        fs::write(&target, b"previous").unwrap();
        fs::write(&capture.video, b"frames").unwrap();
        let error = capture.failed(anyhow::anyhow!("encoder failed"));
        assert!(format!("{error:#}").contains("encoder failed"));
        let partial = fs::read_dir(root)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p != &target)
            .unwrap();
        assert!(error.to_string().contains("demo.partial"));
        assert_eq!(fs::read(partial).unwrap(), b"frames");
        assert_eq!(fs::read(target).unwrap(), b"previous");
    }
}
