//! What tells the server about changes on this machine, on a channel of the kind
//! `changes` (F16, section 6.6 of `docs/plans/server-mode/DESIGN.md`).
//!
//! A folder is watched from before the server gets its list, so no change falls
//! between the two. Each run of the watch without a gap is an era. After a gap a
//! new era begins, no folder is watched in it yet, and the server drops all that
//! it knows (D1). The messages say what is there now, and not what has happened.

use std::collections::{BTreeSet, HashMap};
use std::ffi::OsString;
use std::io;
use std::os::fd::{AsFd as _, AsRawFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use nix::errno::Errno;
use nix::sys::inotify::{AddWatchFlags, InitFlags, Inotify, InotifyEvent, WatchDescriptor};
use tokio::io::unix::AsyncFd;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, split};
use tracing::warn;
use vmlab_link::conn::{Channel, send_message};

use super::message::{Note, Now};
use super::server::{FileServer, look, own_path};
use super::tree::Access;

const WHAT: AddWatchFlags = AddWatchFlags::IN_MODIFY
    .union(AddWatchFlags::IN_ATTRIB)
    .union(AddWatchFlags::IN_CLOSE_WRITE)
    .union(AddWatchFlags::IN_CREATE)
    .union(AddWatchFlags::IN_DELETE)
    .union(AddWatchFlags::IN_MOVED_FROM)
    .union(AddWatchFlags::IN_MOVED_TO)
    .union(AddWatchFlags::IN_DELETE_SELF)
    .union(AddWatchFlags::IN_MOVE_SELF)
    .union(AddWatchFlags::IN_ONLYDIR)
    // `IN_EXCL_UNLINK`, which nix does not name: no word of files without a name.
    .union(AddWatchFlags::from_bits_retain(0x0400_0000));

/// A file that is written all the time gives one message in this time.
const PAUSE: Duration = Duration::from_millis(5);

/// Names that are looked at before the messages about them go out.
const BATCH: usize = 1024;

/// File systems that others can change without a word to this kernel, or that
/// report nothing at all: 9p (the Windows drive in WSL), NFS, SMB, FUSE and
/// virtio-fs, VirtualBox and VMware folders, Ceph, AFS, GFS2, OCFS2.
const SILENT: [u32; 13] = [
    0x0102_1997,
    0x6969,
    0x517B,
    0xFF53_4D42,
    0xFE53_4D42,
    0x6573_5546,
    0x786F_4256,
    0xBACB_ACBC,
    0x00C3_6400,
    0x5346_414F,
    0x0116_1970,
    0x7461_636F,
    0x0BD0_0BD0,
];

struct Watched {
    /// As the server asked for it. A second mount gives a second path.
    paths: Vec<PathBuf>,
    device: u64,
    inode: u64,
}

#[derive(Default)]
struct State {
    /// 0 before the first one.
    era: u64,
    inotify: Option<Arc<Inotify>>,
    folders: HashMap<WatchDescriptor, Watched>,
    /// There was no room for a folder, and this is for the user.
    warning: Option<String>,
    has_warned: bool,
    /// The part of [`Watcher::taken`] that is of these folders.
    counted: u64,
}

pub(crate) struct Watcher {
    state: Mutex<State>,
    /// The watches that this program takes at most, for all servers together.
    most: AtomicU64,
    taken: Arc<AtomicU64>,
}

impl Watcher {
    /// `taken` counts the watches of all watchers that share it.
    pub fn new(taken: Arc<AtomicU64>) -> Self {
        // The other half is for the other programs of the user.
        let limit = std::fs::read_to_string("/proc/sys/fs/inotify/max_user_watches");
        let limit = limit.ok().and_then(|text| text.trim().parse().ok());
        Self {
            state: Mutex::default(),
            most: AtomicU64::new(limit.unwrap_or(8192) / 2),
            taken,
        }
    }

    /// After each change of the folders.
    fn count(&self, state: &mut State) {
        let now = state.folders.len() as u64;
        let before = std::mem::replace(&mut state.counted, now);
        self.taken.fetch_add(now, Ordering::SeqCst);
        self.taken.fetch_sub(before, Ordering::SeqCst);
    }

    #[cfg(test)]
    pub fn set_most(&self, most: u64) {
        self.most.store(most, Ordering::SeqCst);
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Something for the user, one time.
    pub fn take_warning(&self) -> Option<String> {
        self.lock().warning.take()
    }

    /// Watches this folder. Gives the era, or 0 when it is not watched, and the
    /// time from which on a change of it is told.
    pub(super) fn watch(&self, path: &Path, folder: &OwnedFd, clock: &AtomicU64) -> (u64, u64) {
        let mut state = self.lock();
        let is_watched = self.add(&mut state, path, folder);
        let era = if is_watched { state.era } else { 0 };
        // Under the lock, as in `moved`: a folder that is let go of later has a
        // later time.
        (era, clock.load(Ordering::SeqCst))
    }

    fn add(&self, state: &mut State, path: &Path, folder: &OwnedFd) -> bool {
        let Some(inotify) = state.inotify.clone() else {
            return false;
        };
        let Ok(about) = rustix::fs::fstat(folder) else {
            return false;
        };
        let system = rustix::fs::fstatfs(folder).map(|of| of.f_type as u32);
        if system.is_ok_and(|system| SILENT.contains(&system)) {
            return false;
        }
        let count = self.taken.load(Ordering::SeqCst);
        let added = match count < self.most.load(Ordering::SeqCst) {
            true => inotify.add_watch(own_path(folder).as_str(), WHAT),
            false => Err(Errno::ENOSPC),
        };
        match added {
            Ok(watch) => {
                let watched = state.folders.entry(watch).or_insert_with(|| Watched {
                    paths: Vec::new(),
                    device: about.st_dev,
                    inode: about.st_ino,
                });
                if !watched.paths.iter().any(|known| known == path) {
                    watched.paths.push(path.to_owned());
                }
                self.count(state);
                true
            }
            Err(Errno::ENOSPC | Errno::ENOMEM) => {
                if !std::mem::replace(&mut state.has_warned, true) {
                    let text = format!(
                        "vmlab watches {count} folders of this machine for servers, and there is \
                         no room for more. The labs work, but each access to a file in the \
                         other folders is slower. To give it more room, raise the setting \
                         fs.inotify.max_user_watches of this system"
                    );
                    warn!("{text}");
                    state.warning = Some(text);
                }
                false
            }
            Err(_) => false,
        }
    }

    /// A new era, in which no folder is watched yet.
    pub(super) fn begin(&self) -> (u64, Option<Arc<Inotify>>) {
        let mut state = self.lock();
        state.folders.clear();
        self.count(&mut state);
        let made = Inotify::init(InitFlags::IN_NONBLOCK | InitFlags::IN_CLOEXEC);
        state.inotify = match made {
            Ok(inotify) => Some(Arc::new(inotify)),
            Err(error) => {
                warn!("cannot watch folders, so files are slower for the server: {error}");
                None
            }
        };
        // Another program before this one counted too.
        state.era = match state.era {
            0 => rand::random::<u64>() >> 1,
            era => era,
        } + 1;
        (state.era, state.inotify.clone())
    }

    pub(super) fn end(&self) {
        let mut state = self.lock();
        state.inotify = None;
        state.folders.clear();
        self.count(&mut state);
    }

    /// The paths of a folder that moved are wrong now, and those of all below it.
    fn moved(&self, watch: WatchDescriptor, files: &FileServer) -> Vec<Note> {
        let mut state = self.lock();
        let order = files.tick();
        let Some(watched) = state.folders.get(&watch) else {
            return Vec::new();
        };
        let paths = watched.paths.clone();
        let is_below = |watched: &Watched| {
            let mut own = watched.paths.iter();
            own.any(|own| paths.iter().any(|path| own.starts_with(path)))
        };
        let gone = state.folders.extract_if(|_, watched| is_below(watched));
        let gone: Vec<_> = gone.collect();
        self.count(&mut state);
        let mut notes = Vec::new();
        for (watch, Watched { device, inode, .. }) in gone {
            if let Some(inotify) = &state.inotify {
                let _ = inotify.rm_watch(watch);
            }
            notes.push(Note::Unwatched {
                order,
                device,
                inode,
            });
        }
        notes
    }
}

struct Raw(Arc<Inotify>);

impl AsRawFd for Raw {
    fn as_raw_fd(&self) -> RawFd {
        self.0.as_fd().as_raw_fd()
    }
}

/// Tells the server about changes until the channel ends.
pub(crate) async fn serve(channel: Channel, files: Arc<FileServer>) -> anyhow::Result<()> {
    /// No folder is watched when nobody hears of it.
    struct End<'a>(&'a Watcher);
    impl Drop for End<'_> {
        fn drop(&mut self) {
            self.0.end();
        }
    }
    let _end = End(&files.watcher);
    let (mut from, mut to) = split(channel);
    let work = async {
        loop {
            // The lists decide what a name is for the server.
            let mut lists = files.served.changes();
            let (era, inotify) = files.watcher.begin();
            let note = Note::Era(if inotify.is_some() { era } else { 0 });
            send_message(&mut to, &note.encode()).await?;
            let Some(inotify) = inotify else {
                lists.changed().await?;
                continue;
            };
            let inotify = AsyncFd::new(Raw(inotify))?;
            loop {
                let notes = tokio::select! {
                    changed = lists.changed() => {
                        changed?;
                        break;
                    }
                    notes = next(&inotify, &files) => notes?,
                };
                let Some(notes) = notes else { break };
                for note in notes {
                    send_message(&mut to, &note.encode()).await?;
                }
                to.flush().await?;
                tokio::time::sleep(PAUSE).await;
            }
        }
    };
    let mut end = [0];
    tokio::select! {
        done = work => done,
        // The server says nothing here, so this is the end.
        _ = from.read(&mut end) => Ok(()),
    }
}

/// The messages about the next changes. `None` when there is a gap.
async fn next(
    inotify: &AsyncFd<Raw>,
    files: &Arc<FileServer>,
) -> anyhow::Result<Option<Vec<Note>>> {
    let mut events = Vec::new();
    loop {
        let mut ready = inotify.readable().await?;
        while events.len() < BATCH {
            match inotify.get_ref().0.read_events() {
                Ok(more) => events.extend(more),
                Err(Errno::EAGAIN) => {
                    ready.clear_ready();
                    break;
                }
                Err(Errno::EINTR) => {}
                Err(error) => return Err(io::Error::from(error).into()),
            }
        }
        if !events.is_empty() {
            break;
        }
    }
    let files = files.clone();
    // It looks at the disk.
    Ok(tokio::task::spawn_blocking(move || notes(&files, events)).await?)
}

pub(super) fn notes(files: &FileServer, events: Vec<InotifyEvent>) -> Option<Vec<Note>> {
    let gap = AddWatchFlags::IN_Q_OVERFLOW | AddWatchFlags::IN_UNMOUNT;
    let mut names: BTreeSet<(PathBuf, OsString)> = BTreeSet::new();
    let mut folders = HashMap::new();
    let mut notes = Vec::new();
    for event in events {
        if event.mask.intersects(gap) {
            return None;
        }
        let state = files.watcher.lock();
        let watched = state.folders.get(&event.wd);
        let watched = watched.map(|of| (of.paths.clone(), (of.device, of.inode)));
        drop(state);
        // One of a folder that was let go of.
        let Some((paths, id)) = watched else { continue };
        for path in paths {
            match (&event.name, path.parent(), path.file_name()) {
                (Some(name), ..) => {
                    folders.insert(path.clone(), (event.wd, id));
                    names.insert((path, name.clone()));
                }
                // The folder itself.
                (None, Some(parent), Some(name)) => {
                    names.insert((parent.to_owned(), name.to_owned()));
                }
                // There is nothing above the root.
                (None, ..) => {}
            }
        }
        if event.mask.contains(AddWatchFlags::IN_MOVE_SELF) {
            notes.extend(files.watcher.moved(event.wd, files));
        }
        if event.mask.contains(AddWatchFlags::IN_IGNORED) {
            let mut state = files.watcher.lock();
            state.folders.remove(&event.wd);
            files.watcher.count(&mut state);
        }
    }
    let view = files.served.view();
    for (folder, name) in names {
        let path = folder.join(&name);
        // The server must not learn that there is such a name.
        if view.tree.access(&path) == Access::Refused {
            continue;
        }
        let _all = files.order.write().unwrap_or_else(PoisonError::into_inner);
        // It can have another place since, because it or a folder above it was moved.
        // The server must not learn what happens there, or that the name is gone. No
        // rename by the server comes between this and the look at the name.
        if let Some((watch, id)) = folders.get(&folder)
            && !look(&view, &folder).is_ok_and(|of| (of.device, of.inode) == *id)
        {
            notes.extend(files.watcher.moved(*watch, files));
            continue;
        }
        let order = files.tick();
        let now = match look(&view, &path) {
            Ok(attributes) => Now::There(attributes),
            Err(rustix::io::Errno::NOENT) => Now::Gone,
            Err(_) => Now::Unknown,
        };
        notes.push(Note::Changed {
            order,
            folder,
            name,
            now,
        });
    }
    Some(notes)
}
