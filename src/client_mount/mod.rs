//! The files of a client as a folder on the server (F1 to F4 in section 6 of
//! `docs/plans/server-mode/DESIGN.md`, PRD §23.4). Unfinished, and in no
//! release.
//!
//! The link daemon makes one mount for each client, at
//! `clients/<number>/root` in its state folder. Only the account of the link
//! daemon can reach it. This program must never use a file below it: it is the
//! one that has to answer for them (P2).
//!
//! - [`remote`] has the requests to the client, also over a cut (section 9),
//! - [`tree`] has what is known of the files, and for how long (F16),
//! - [`files`] does what the programs want, with those two,
//! - [`fuse`] is the way between it and the kernel.

mod files;
mod fuse;
mod remote;
#[cfg(test)]
mod tests;
mod tree;
#[cfg(test)]
pub(crate) use tests::can_mount;

use std::collections::HashMap;
use std::fs::File;
use std::os::unix::ffi::OsStringExt as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context as _, Result, bail, ensure};
use nix::fcntl::{Flock, FlockArg};
use tracing::{info, warn};
use vmlab_link::accounts::ClientNumber;
use vmlab_link::conn::Channel;

use crate::client_files::message::{Answer, Request};
use crate::client_paths::{self, CLIENTS};
use files::Files;
use fuse::Mounted;

/// What the kernel calls these mounts.
const KIND: &str = "fuse.vmlab-client";

/// The kernel follows no link in such a mount, whatever program asks (F6). To read
/// what a link says still works.
const NO_LINKS: &str = "nosymfollow";

/// The first version of `fusermount3` that knows it.
const FUSERMOUNT: [u32; 3] = [3, 17, 1];

/// The next try to take away a mount that a program still uses.
const AGAIN: Duration = Duration::from_secs(10);

/// The mounts of this link daemon.
pub(crate) struct Mounts {
    /// Its real path. `Err` says why there can be no mounts.
    folder: Result<(PathBuf, Flock<File>), String>,
    clients: tokio::sync::Mutex<HashMap<ClientNumber, Arc<Client>>>,
}

pub(crate) struct Client {
    files: Arc<Files>,
    mounted: Mutex<Option<Mounted>>,
    root: PathBuf,
}

impl Mounts {
    /// Takes away what a link daemon before this one left behind (F2).
    pub fn open(state: &Path) -> Self {
        let folder = prepare(&state.join(CLIENTS)).map_err(|error| {
            let text = format!("{error:#}");
            warn!("the files of clients cannot be used here: {text}");
            text
        });
        Self {
            folder,
            clients: tokio::sync::Mutex::default(),
        }
    }

    /// The folder of this client. It needs no mount, and looks at none.
    pub fn place(&self, number: ClientNumber) -> Result<client_paths::Client> {
        match &self.folder {
            Ok((folder, _)) => Ok(client_paths::Client::new(folder.join(number.to_string()))),
            Err(error) => bail!("{error}"),
        }
    }

    /// The mount of this client. It is made when it is not there, and stays until
    /// the client is removed or this program ends: a lab can use it at any time.
    pub async fn client(&self, number: ClientNumber) -> Result<Arc<Client>> {
        let (folder, _) = match &self.folder {
            Ok(folder) => folder,
            Err(error) => bail!("{error}"),
        };
        // Under the lock, so that two channels do not make two mounts.
        let mut clients = self.clients.lock().await;
        if let Some(client) = clients.get(&number)
            && !client.is_over()
        {
            return Ok(client.clone());
        }
        let own = folder.join(number.to_string());
        let runtime = tokio::runtime::Handle::current();
        let made = tokio::task::spawn_blocking(move || Client::mount(&own, runtime));
        let client = Arc::new(made.await??);
        info!(client = %number, "its files are at {}", client.root.display());
        clients.insert(number, client.clone());
        Ok(client)
    }

    /// The mount of this client, when it has one.
    pub async fn present(&self, number: ClientNumber) -> Option<Arc<Client>> {
        let clients = self.clients.lock().await;
        clients.get(&number).filter(|it| !it.is_over()).cloned()
    }

    /// The client was removed. Its files give errors at once, and the mount goes
    /// when no program uses it any more.
    pub async fn remove(&self, number: ClientNumber) {
        let Some(client) = self.clients.lock().await.remove(&number) else {
            return;
        };
        client.files.remote.remove();
        loop {
            let ending = client.clone();
            match tokio::task::spawn_blocking(move || ending.unmount(false)).await {
                Ok(true) => return,
                Ok(false) => tokio::time::sleep(AGAIN).await,
                Err(error) => return warn!("cannot take a mount away: {error}"),
            }
        }
    }
}

impl Client {
    fn mount(own: &Path, runtime: tokio::runtime::Handle) -> Result<Self> {
        let root = client_paths::Client::new(own.to_owned()).mount();
        private_folder(own)?;
        private_folder(&root)?;
        take_away(&root)?;
        // `fusermount3` wants a folder that its user can write to. After the mount
        // the folder below takes no writes, so that nothing lands on this disk when
        // the mount is gone. Only this handle leads there then (D15).
        let below = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(nix::libc::O_DIRECTORY | nix::libc::O_NOFOLLOW)
            .open(&root)
            .with_context(|| format!("opening {}", root.display()))?;
        let rights = |mode| below.set_permissions(std::fs::Permissions::from_mode(mode));
        rights(0o700)?;
        let files = Files::new();
        // A client that never opens its channel for files lets nobody wait for ever.
        {
            let _runtime = runtime.enter();
            files.remote.lost(tokio::time::Instant::now());
        }
        let mounted = fuse::mount(&files, &root, runtime);
        rights(0o500)?;
        let mounted = match mounted {
            Ok(mounted) => mounted,
            Err(error) => {
                check_fusermount()?;
                return Err(error).with_context(|| format!("mounting {}", root.display()));
            }
        };
        ensure!(
            follows_no_links(&root)?,
            "the mount {} would follow links to files of the server",
            root.display()
        );
        Ok(Self {
            files,
            mounted: Mutex::new(Some(mounted)),
            root,
        })
    }

    #[cfg(test)]
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn is_over(&self) -> bool {
        let mounted = self.mounted.lock().unwrap_or_else(PoisonError::into_inner);
        mounted.as_ref().is_none_or(Mounted::is_over)
    }

    /// Takes the mount away. `false` when a program still uses it. With `is_forced`
    /// it goes all the same, and those programs keep what they have open.
    fn unmount(&self, is_forced: bool) -> bool {
        let mut mounted = self.mounted.lock().unwrap_or_else(PoisonError::into_inner);
        let is_over = mounted.as_ref().is_none_or(Mounted::is_over);
        if !is_over && !fusermount(&self.root, is_forced) {
            return false;
        }
        // It is gone already, so this only ends the threads.
        *mounted = None;
        true
    }

    /// The labs that the client serves files for, and the stamp of each list.
    pub async fn labs(&self) -> Result<Vec<(PathBuf, u64)>> {
        let reply = self.files.remote.ask(Request::Allowed).await?;
        Ok(reply.labs)
    }

    /// Tells the client that this lab is down (F9).
    pub async fn release(&self, lab: PathBuf, stamp: u64) -> Result<()> {
        let request = Request::Release { lab, stamp };
        self.files.remote.ask(request).await?;
        Ok(())
    }

    /// Asks the client for files over this channel, until it ends.
    pub async fn serve_files(&self, channel: Channel) {
        self.files.remote.serve(channel).await;
    }

    /// Hears of changes of the files over this channel, until it ends.
    pub async fn serve_changes(&self, channel: Channel) {
        self.files.listen(channel).await;
    }
}

fn private_folder(path: &Path) -> Result<()> {
    match std::fs::DirBuilder::new().mode(0o700).create(path) {
        Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => {
            Err(error).with_context(|| format!("creating {}", path.display()))
        }
        _ => Ok(()),
    }
}

/// Only one link daemon of an account has mounts: a second one would take away
/// those of the first.
fn prepare(folder: &Path) -> Result<(PathBuf, Flock<File>)> {
    if let Some(state) = folder.parent() {
        crate::paths::ensure_dir(state)?;
    }
    private_folder(folder)?;
    let folder = folder
        .canonicalize()
        .with_context(|| format!("reading {}", folder.display()))?;
    let lock = folder.join("lock");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock)
        .with_context(|| format!("opening {}", lock.display()))?;
    let lock = Flock::lock(file, FlockArg::LockExclusiveNonblock)
        .map_err(|_| anyhow::anyhow!("another link daemon of this account runs already"))?;
    for mount in mounts_in(&folder)? {
        info!(
            "taking away the mount {} of an earlier run",
            mount.display()
        );
        fusermount(&mount, true);
    }
    Ok((folder, lock))
}

/// The mounts of this kind below this folder.
fn mounts_in(folder: &Path) -> Result<Vec<PathBuf>> {
    let mounts = mounts()?.into_iter().map(|(path, _)| path);
    Ok(mounts.filter(|path| path.starts_with(folder)).collect())
}

/// The mounts of this kind and their options, from the list of the kernel. To
/// look at a dead one itself would only give an error.
fn mounts() -> Result<Vec<(PathBuf, Vec<u8>)>> {
    let list = std::fs::read("/proc/self/mountinfo").context("reading the list of mounts")?;
    let lines = list.split(|byte| *byte == b'\n');
    let mounts = lines.filter_map(|line| {
        let mut fields = line.split(|byte| *byte == b' ');
        let path = fields.nth(4)?;
        let options = fields.next()?;
        let kind = fields.skip_while(|field| *field != b"-").nth(1)?;
        (kind == KIND.as_bytes()).then(|| (plain_path(path), options.to_owned()))
    });
    Ok(mounts.collect())
}

fn follows_no_links(root: &Path) -> Result<bool> {
    let mounts = mounts()?;
    // The last one is on top.
    let own = mounts.iter().rfind(|(path, _)| path == root);
    Ok(own.is_some_and(|(_, options)| {
        let mut options = options.split(|byte| *byte == b',');
        options.any(|option| option == NO_LINKS.as_bytes())
    }))
}

/// `fusermount3` has to be there, and know all that a mount needs.
pub(crate) fn check_fusermount() -> Result<()> {
    let [major, minor, patch] = FUSERMOUNT;
    let needs = format!(
        "server mode needs `fusermount3` {major}.{minor}.{patch} or newer, of the package fuse3"
    );
    let output = Command::new("fusermount3").arg("--version").output();
    let output = output.with_context(|| needs.clone())?;
    let text = String::from_utf8_lossy(&output.stdout);
    let version = text.split_whitespace().last().unwrap_or_default();
    ensure!(
        version_of(version).is_some_and(|version| version >= FUSERMOUNT),
        "{needs}, and this one is \"{version}\""
    );
    Ok(())
}

fn version_of(text: &str) -> Option<[u32; 3]> {
    let mut numbers = text.split('.').map(|part| {
        let end = part.find(|c: char| !c.is_ascii_digit());
        part[..end.unwrap_or(part.len())].parse().ok()
    });
    let mut next = || numbers.next().unwrap_or(Some(0));
    Some([next()?, next()?, next()?])
}

/// The kernel writes a space in a path as `\040`.
fn plain_path(text: &[u8]) -> PathBuf {
    let mut path = Vec::new();
    let mut rest = text;
    while let Some((first, after)) = rest.split_first() {
        let digits = (*first == b'\\').then(|| after.get(..3)).flatten();
        let code = digits
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| u8::from_str_radix(digits, 8).ok());
        match code {
            Some(byte) => {
                path.push(byte);
                rest = &after[3..];
            }
            None => {
                path.push(*first);
                rest = after;
            }
        }
    }
    std::ffi::OsString::from_vec(path).into()
}

/// Takes away all mounts of this kind at this place.
fn take_away(root: &Path) -> Result<()> {
    for _ in 0..8 {
        if !mounts_in(root)?.iter().any(|mount| mount == root) {
            return Ok(());
        }
        fusermount(root, true);
    }
    let is_there = mounts_in(root)?.iter().any(|mount| mount == root);
    ensure!(
        !is_there,
        "cannot take away the old mount {}",
        root.display()
    );
    Ok(())
}

/// `false` when it is still there. With `is_lazy` it goes at once, also when a
/// program uses it.
fn fusermount(mount: &Path, is_lazy: bool) -> bool {
    let how = if is_lazy { "-uz" } else { "-u" };
    let done = Command::new("fusermount3")
        .arg(how)
        .arg("--")
        .arg(mount)
        .output();
    match done {
        Ok(output) => output.status.success(),
        Err(error) => {
            warn!("cannot run fusermount3: {error}");
            false
        }
    }
}
