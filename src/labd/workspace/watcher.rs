//! The host-side watcher, and the debounce that governs when what it reports
//! may be read (PRD §19.6).
//!
//! **Per-path debounce is not a performance tweak.** Editors write a temp and
//! rename, compilers write in chunks, and without a quiet period the syncer
//! reads a file mid-write — so a path is only reconciled once it has stopped
//! moving. Everything still in flight is *deferred*, never guessed at.
//!
//! [`Debounce`] serves **both directions**: the same rule governs a path this
//! watcher reported and a path the guest's own dirty set drained, because an
//! editor writes a temp and renames it whichever side it is running on — and
//! guest→host the torn read would land on the *canonical* copy. Deferring is
//! also what makes a burst **de-prioritise rather than drop**: a path that
//! keeps moving keeps waiting, and a single save elsewhere goes on ahead of
//! it.
//!
//! **Registration is per directory and pruned.** `inotify` costs one watch
//! descriptor per directory, `max_user_watches` defaults to 8192, and a
//! `node_modules` tree is routinely tens of thousands of directories — so
//! registering recursively is *silently incomplete*, which is the exact
//! failure class that disqualified the share transports. The watcher is handed
//! the directory list the scan already produced, which has every guest-owned
//! subtree pruned out of it by construction.
//!
//! **A name is not a directory.** The kernel drops a watch with its directory,
//! and a directory deleted and made again between two scans is listed under
//! the same name as before. So registration asks the kernel about every
//! directory of every scan — a watch already placed answers with the
//! descriptor it has, a new directory with a new one — and an `IN_IGNORED`
//! takes the name out of the registry and asks for a walk.
//!
//! A named directory change needs a walk to register new watches, but only
//! that subtree loses coverage. An overflow can affect the entire host tree.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use nix::sys::inotify::{AddWatchFlags, InitFlags, Inotify, InotifyEvent, WatchDescriptor};
use tokio::sync::mpsc;

use super::ignore::join_rel;
use crate::sync::LockRecover;

/// How long a path must be still before it is read. Long enough to cover an
/// editor's write-temp-then-rename and a compiler's chunked write, short
/// enough that a save feels immediate guest-side.
pub const QUIET: Duration = Duration::from_millis(250);

/// How long a poll waits before rechecking whether the watch was stopped.
const POLL_MS: u16 = 250;

/// What every directory watch asks for. Symlinks are entries to report, never
/// directories to descend, so a watch never follows one.
const FLAGS: AddWatchFlags = AddWatchFlags::IN_MODIFY
    .union(AddWatchFlags::IN_ATTRIB)
    .union(AddWatchFlags::IN_CREATE)
    .union(AddWatchFlags::IN_DELETE)
    .union(AddWatchFlags::IN_MOVED_FROM)
    .union(AddWatchFlags::IN_MOVED_TO)
    .union(AddWatchFlags::IN_DELETE_SELF)
    .union(AddWatchFlags::IN_MOVE_SELF)
    .union(AddWatchFlags::IN_CLOSE_WRITE)
    .union(AddWatchFlags::IN_ONLYDIR)
    .union(AddWatchFlags::IN_DONT_FOLLOW);

/// What the host watcher reports. Paths, never event kinds — the kinds
/// disagree between platforms and between one write and the next, and the
/// syncer decides from the ledger anyway.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostEvent {
    /// Something happened at this root-relative path.
    Touched(String),
    /// Walk and re-register, checking content below this name.
    Directory(String),
    /// Coverage was lost. Walk the tree again; it never matters which of the
    /// several causes fired.
    Rescan,
}

/// Which directory each watch descriptor is on, both ways round: the
/// registrar works in paths and the event pump works in descriptors.
#[derive(Default)]
struct Registry {
    by_dir: HashMap<String, WatchDescriptor>,
    by_wd: HashMap<WatchDescriptor, String>,
}

/// A running host-side watch over one workspace.
pub struct HostWatch {
    inotify: Arc<Inotify>,
    registry: Arc<std::sync::Mutex<Registry>>,
    stop: Arc<AtomicBool>,
    /// Held across the pump's read and its sends — see [`HostWatch::settle`].
    reading: Arc<std::sync::Mutex<()>>,
    pub events: mpsc::UnboundedReceiver<HostEvent>,
}

impl HostWatch {
    /// Start the watcher, registering nothing yet — the first
    /// [`register`](HostWatch::register) does that from the scan's own
    /// directory list, so the watch and the ignore rules can never disagree.
    pub fn start(root: &Path) -> Result<HostWatch> {
        Self::start_with_reader(root, Inotify::read_events)
    }

    pub(super) fn start_with_reader(
        root: &Path,
        read_events: impl Fn(&Inotify) -> nix::Result<Vec<InotifyEvent>> + Send + 'static,
    ) -> Result<HostWatch> {
        let inotify = Arc::new(
            Inotify::init(InitFlags::IN_NONBLOCK | InitFlags::IN_CLOEXEC)
                .context("starting the workspace watcher")?,
        );
        let (tx, events) = mpsc::unbounded_channel();
        let stop = Arc::new(AtomicBool::new(false));
        let registry = Arc::new(std::sync::Mutex::new(Registry::default()));
        let reading = Arc::new(std::sync::Mutex::new(()));
        // A blocking read loop on its own thread: `inotify` has no async
        // surface worth the wrapper, and the tree walk that answers a rescan
        // is blocking anyway.
        {
            let (inotify, stop, registry, reading) = (
                inotify.clone(),
                stop.clone(),
                registry.clone(),
                reading.clone(),
            );
            let root = root.to_path_buf();
            std::thread::Builder::new()
                .name("vmlab-workspace-watch".into())
                .spawn(move || {
                    if let Err(error) = pump(&inotify, &stop, &registry, &reading, &tx, read_events) {
                        tracing::warn!(workspace = %root.display(), "workspace watcher failed: {error:#}");
                    }
                    // Dropping the sender tells the syncer to reopen and rescan.
                })
                .context("starting the workspace watcher thread")?;
        }
        Ok(HostWatch {
            inotify,
            registry,
            stop,
            reading,
            events,
        })
    }

    /// Everything the kernel has queued for this watch up to now, whether the
    /// pump thread has read it yet or not.
    ///
    /// The kernel queues an event inside the write that causes it, so a save
    /// that returned before this call is in the answer. That is what lets
    /// `dev sync flush` promise every write made before it was issued: the
    /// channel alone cannot, because the pump may still be between its poll
    /// and its send.
    pub fn settle(&mut self) -> Vec<HostEvent> {
        let _reading = self.reading.lock_recover();
        let mut out = Vec::new();
        while let Ok(event) = self.events.try_recv() {
            out.push(event);
        }
        // A single read takes only one buffer. A burst can leave saves made
        // before the flush behind that buffer while the pump waits on this lock.
        use nix::errno::Errno;
        loop {
            match self.inotify.read_events() {
                Ok(events) => out.extend(decode(events, &self.registry)),
                Err(Errno::EAGAIN) => break,
                Err(Errno::EINTR) => continue,
                Err(_) => {
                    out.push(HostEvent::Rescan);
                    break;
                }
            }
        }
        out
    }

    /// Bring the registered set in line with `dirs` — the directories the
    /// scan just walked, which already exclude everything guest-owned.
    ///
    /// A directory that cannot be registered is reported as a whole-tree
    /// rescan rather than passed over: a subtree that quietly stops being
    /// watched is the silent failure this design refuses.
    pub fn register(&self, root: &Path, dirs: &[String]) -> Vec<String> {
        let wanted: BTreeSet<&String> = dirs.iter().collect();
        let mut registry = self.registry.lock_recover();
        let stale: Vec<String> = registry
            .by_dir
            .keys()
            .filter(|dir| !wanted.contains(dir))
            .cloned()
            .collect();
        for dir in stale {
            if let Some(wd) = registry.by_dir.remove(&dir) {
                registry.by_wd.remove(&wd);
                let _ = self.inotify.rm_watch(wd);
            }
        }
        let mut failed = Vec::new();
        for dir in dirs {
            let path = if dir.is_empty() {
                root.to_path_buf()
            } else {
                root.join(dir)
            };
            // Asked for every directory, every time, and not only for a name
            // the map lacks: the kernel drops a watch with its directory, so a
            // name that was deleted and made again between two scans is in the
            // map on a descriptor that reports nothing. Adding a watch that
            // is already placed costs one call and returns the descriptor it
            // has, so a different answer is what says the name now belongs to
            // another directory.
            let wd = match self.inotify.add_watch(&path, FLAGS) {
                Ok(wd) => wd,
                Err(e) => {
                    // The watch this name had, if any, is on a directory that
                    // is no longer here.
                    if let Some(old) = registry.by_dir.remove(dir)
                        && registry.by_wd.get(&old) == Some(dir)
                    {
                        registry.by_wd.remove(&old);
                        let _ = self.inotify.rm_watch(old);
                    }
                    failed.push(format!("{}: {e}", path.display()));
                    continue;
                }
            };
            if registry.by_dir.get(dir) == Some(&wd) {
                continue;
            }
            // The directory this name had before, where it still exists, was
            // moved: it is watched again under its new name if the scan
            // listed it there, and not at all otherwise.
            if let Some(old) = registry.by_dir.insert(dir.clone(), wd)
                && registry.by_wd.get(&old) == Some(dir)
            {
                registry.by_wd.remove(&old);
                let _ = self.inotify.rm_watch(old);
            }
            // The directory was known under another name: a rename. That name
            // gets its own answer when its turn comes, or on the next scan.
            if let Some(was) = registry.by_wd.insert(wd, dir.clone())
                && was != *dir
                && registry.by_dir.get(&was) == Some(&wd)
            {
                registry.by_dir.remove(&was);
            }
        }
        failed
    }

    /// How many directories are registered right now.
    #[cfg(test)]
    pub fn registered(&self) -> usize {
        self.registry.lock_recover().by_dir.len()
    }
}

impl Drop for HostWatch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Read events until the watch is dropped, turning each into a path relative
/// to the workspace root.
///
/// A read and the sends it produces happen under `reading`, so whoever holds
/// that lock knows every event the kernel handed this thread is already in
/// the channel — which is what [`HostWatch::settle`] relies on.
fn pump(
    inotify: &Inotify,
    stop: &AtomicBool,
    registry: &std::sync::Mutex<Registry>,
    reading: &std::sync::Mutex<()>,
    tx: &mpsc::UnboundedSender<HostEvent>,
    read_events: impl Fn(&Inotify) -> nix::Result<Vec<InotifyEvent>>,
) -> Result<()> {
    use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
    use std::os::fd::AsFd;

    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let fd = inotify.as_fd();
        let mut fds = [PollFd::new(fd, PollFlags::POLLIN)];
        match poll(&mut fds, PollTimeout::from(POLL_MS)) {
            Ok(0) => continue,
            Ok(_) => {}
            Err(nix::errno::Errno::EINTR) => continue,
            Err(error) => return Err(error).context("polling inotify"),
        }
        let _reading = reading.lock_recover();
        let events = match read_events(inotify) {
            Ok(events) => events,
            Err(nix::errno::Errno::EAGAIN) | Err(nix::errno::Errno::EINTR) => continue,
            Err(error) => return Err(error).context("reading inotify events"),
        };
        for event in decode(events, registry) {
            if tx.send(event).is_err() {
                return Ok(());
            }
        }
    }
}

/// Turn what the kernel read into what the syncer acts on.
fn decode(events: Vec<InotifyEvent>, registry: &std::sync::Mutex<Registry>) -> Vec<HostEvent> {
    use nix::sys::inotify::AddWatchFlags as F;
    let mut out = Vec::new();
    for event in events {
        // The queue overflowed: the kernel drops events whole-tree, so
        // nothing partial can be recovered from what did arrive.
        if event.mask.contains(F::IN_Q_OVERFLOW) {
            out.push(HostEvent::Rescan);
            continue;
        }
        // The kernel took this watch away: its directory was deleted, or the
        // registrar removed it. Where the registry still holds it the
        // directory went by itself, and the name must not keep a descriptor
        // that reports nothing — a directory made again under it would never
        // be watched. Forgetting it is what makes the walk that answers this
        // place a new one.
        if event.mask.contains(F::IN_IGNORED) {
            let mut registry = registry.lock_recover();
            if let Some(dir) = registry.by_wd.remove(&event.wd) {
                if registry.by_dir.get(&dir) == Some(&event.wd) {
                    registry.by_dir.remove(&dir);
                }
                out.push(HostEvent::Rescan);
            }
            continue;
        }
        let dir = registry.lock_recover().by_wd.get(&event.wd).cloned();
        let Some(dir) = dir else {
            // A descriptor the registry no longer holds: the watch set
            // moved under this event. Coverage is in doubt, so say so
            // rather than dropping it.
            out.push(HostEvent::Rescan);
            continue;
        };
        let rel = match event.name.as_ref().and_then(|n| n.to_str()) {
            Some(name) => join_rel(&dir, name),
            // An event about the watched directory itself.
            None => dir,
        };
        if event.mask.contains(F::IN_ISDIR) {
            if rel.is_empty() {
                out.push(HostEvent::Rescan);
            } else {
                out.push(HostEvent::Directory(rel.clone()));
            }
        }
        out.push(HostEvent::Touched(rel));
    }
    out
}

/// Paths that have been touched and are not yet still enough to read.
///
/// Per path, not per tree: a burst under one subtree must not hold up a single
/// save elsewhere.
#[derive(Debug, Default)]
pub struct Debounce {
    quiet: Duration,
    seen: HashMap<String, Instant>,
}

impl Debounce {
    pub fn new(quiet: Duration) -> Debounce {
        Debounce {
            quiet,
            seen: HashMap::new(),
        }
    }

    /// Something happened at `path`: its quiet period starts again.
    pub fn touch(&mut self, path: String, now: Instant) {
        self.seen.insert(path, now);
    }

    /// The paths that have been still for the whole quiet period, removed
    /// from the pending set.
    pub fn settled(&mut self, now: Instant) -> Vec<String> {
        let settled: Vec<String> = self
            .seen
            .iter()
            .filter(|(_, seen)| now.duration_since(**seen) >= self.quiet)
            .map(|(path, _)| path.clone())
            .collect();
        for path in &settled {
            self.seen.remove(path);
        }
        settled
    }

    /// What is still moving — deferred rather than read, and handed to the
    /// reconciliation as undecided so nothing torn is ever propagated.
    pub fn in_flight(&self) -> BTreeSet<String> {
        self.seen.keys().cloned().collect()
    }

    /// How long until the next path settles, if anything is pending.
    pub fn next_wake(&self, now: Instant) -> Option<Duration> {
        self.seen
            .values()
            .map(|seen| self.quiet.saturating_sub(now.duration_since(*seen)))
            .min()
    }

    /// Whether nothing is in its quiet period.
    pub fn is_empty(&self) -> bool {
        self.seen.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(base: Instant, ms: u64) -> Instant {
        base + Duration::from_millis(ms)
    }

    /// A path is read only once it has stopped moving. A compiler writing in
    /// chunks keeps pushing its own deadline out, which is the whole point:
    /// a partial read would write a torn version across the seam.
    #[test]
    fn a_path_settles_only_after_it_goes_quiet() {
        let base = Instant::now();
        let mut debounce = Debounce::new(Duration::from_millis(100));
        debounce.touch("a.txt".into(), base);
        assert!(debounce.settled(at(base, 50)).is_empty());
        debounce.touch("a.txt".into(), at(base, 60));
        assert!(debounce.settled(at(base, 120)).is_empty(), "still moving");
        assert_eq!(debounce.settled(at(base, 161)), vec!["a.txt".to_string()]);
        assert!(debounce.is_empty());
    }

    /// Per path, not per tree: a burst under one subtree must not starve a
    /// single save somewhere else. The busy path is **de-prioritised, not
    /// dropped** — it stays in flight, and the syncer picks it up on the pass
    /// after it finally goes quiet.
    #[test]
    fn one_busy_path_does_not_hold_up_another() {
        let base = Instant::now();
        let mut debounce = Debounce::new(Duration::from_millis(100));
        debounce.touch("quiet.rs".into(), base);
        for tick in [0, 40, 80, 120] {
            debounce.touch("busy.log".into(), at(base, tick));
        }
        assert_eq!(
            debounce.settled(at(base, 130)),
            vec!["quiet.rs".to_string()]
        );
        assert_eq!(
            debounce.in_flight(),
            BTreeSet::from(["busy.log".to_string()])
        );
    }

    /// What is still in flight is handed to the reconciliation as undecided,
    /// so a file being written is deferred rather than read.
    #[test]
    fn what_is_still_moving_is_reported_as_in_flight() {
        let base = Instant::now();
        let mut debounce = Debounce::new(Duration::from_millis(100));
        debounce.touch("a.txt".into(), base);
        assert_eq!(debounce.in_flight(), BTreeSet::from(["a.txt".to_string()]));
        assert_eq!(debounce.next_wake(base), Some(Duration::from_millis(100)));
        assert_eq!(
            debounce.next_wake(at(base, 60)),
            Some(Duration::from_millis(40))
        );
        assert_eq!(debounce.next_wake(at(base, 200)), Some(Duration::ZERO));
        debounce.settled(at(base, 200));
        assert_eq!(debounce.next_wake(at(base, 200)), None);
    }

    /// The watch reports a real host-side edit as a path, and registration
    /// covers what the scan handed it.
    #[tokio::test]
    async fn a_host_side_edit_arrives_as_a_path() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        let mut watch = HostWatch::start(dir.path()).unwrap();
        assert!(
            watch
                .register(dir.path(), &["".to_string(), "src".to_string()])
                .is_empty()
        );
        assert_eq!(watch.registered(), 2);

        std::fs::write(dir.path().join("src/main.rs"), "fn main() {}").unwrap();
        let mut touched = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout_at(deadline, watch.events.recv()).await {
                Ok(Some(HostEvent::Touched(path))) => {
                    touched.push(path.clone());
                    if path == "src/main.rs" {
                        break;
                    }
                }
                Ok(Some(HostEvent::Rescan | HostEvent::Directory(_))) => {}
                Ok(None) | Err(_) => break,
            }
        }
        assert!(touched.contains(&"src/main.rs".to_string()), "{touched:?}");
    }

    /// A guest-owned tree costs no watch descriptors, because the watcher is
    /// handed the scan's already-pruned list and never walks for itself.
    #[tokio::test]
    async fn registration_drops_directories_that_left_the_scan() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("node_modules")).unwrap();
        let watch = HostWatch::start(dir.path()).unwrap();
        watch.register(dir.path(), &["".to_string(), "node_modules".to_string()]);
        assert_eq!(watch.registered(), 2);
        watch.register(dir.path(), &["".to_string()]);
        assert_eq!(watch.registered(), 1);
    }

    #[test]
    fn settling_reads_the_whole_kernel_backlog() {
        let dir = tempfile::tempdir().unwrap();
        // Leave the queue to the synchronous drain, as when the pump has
        // been descheduled through a burst.
        let (_tx, events) = mpsc::unbounded_channel();
        let mut watch = HostWatch {
            inotify: Arc::new(
                Inotify::init(InitFlags::IN_NONBLOCK | InitFlags::IN_CLOEXEC).unwrap(),
            ),
            registry: Arc::default(),
            stop: Arc::default(),
            reading: Arc::default(),
            events,
        };
        assert!(watch.register(dir.path(), &[String::new()]).is_empty());
        for i in 0..256 {
            std::fs::write(dir.path().join(format!("edit-{i}")), "x").unwrap();
        }
        let events = watch.settle();
        assert!(events.contains(&HostEvent::Touched("edit-255".into())));
        assert!(watch.settle().is_empty());
    }

    #[test]
    fn mkdir_limits_lost_coverage_to_the_new_directory() {
        let dir = tempfile::tempdir().unwrap();
        let mut watch = HostWatch::start(dir.path()).unwrap();
        assert!(watch.register(dir.path(), &[String::new()]).is_empty());
        std::fs::create_dir(dir.path().join("new")).unwrap();
        let events = watch.settle();
        assert!(events.contains(&HostEvent::Directory("new".into())));
        assert!(!events.contains(&HostEvent::Rescan));
    }

    /// The kernel drops a watch with its directory, so a directory deleted
    /// and made again between two scans — `rm -rf dist && mkdir dist`, a
    /// branch switch away and back — has to be given a new one, although the
    /// scan lists the same names as before. The kernel queues an event inside
    /// the write that causes it, so nothing here waits.
    #[test]
    fn a_directory_made_again_is_watched_again() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("d")).unwrap();
        let mut watch = HostWatch::start(dir.path()).unwrap();
        let dirs = vec![String::new(), "d".to_string()];
        assert!(watch.register(dir.path(), &dirs).is_empty());
        std::fs::remove_dir(dir.path().join("d")).unwrap();
        std::fs::create_dir(dir.path().join("d")).unwrap();
        let first = watch.settle();
        assert!(first.contains(&HostEvent::Rescan), "{first:?}");
        // The scan that answers the rescan finds the same directory list.
        assert!(watch.register(dir.path(), &dirs).is_empty());
        assert_eq!(watch.registered(), 2);
        std::fs::write(dir.path().join("d/new.rs"), "x").unwrap();
        std::fs::write(dir.path().join("top.rs"), "x").unwrap();
        let events = watch.settle();
        assert!(
            events.contains(&HostEvent::Touched("top.rs".into())),
            "{events:?}"
        );
        assert!(
            events.contains(&HostEvent::Touched("d/new.rs".into())),
            "the directory made again is not watched: {events:?}"
        );
    }

    /// The same when the scan runs before the watcher has read that the old
    /// watch is gone: registration asks the kernel about every directory, so
    /// it does not depend on which of the two comes first.
    #[test]
    fn a_directory_made_again_is_watched_before_its_events_are_read() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("d")).unwrap();
        let mut watch = HostWatch::start(dir.path()).unwrap();
        let dirs = vec![String::new(), "d".to_string()];
        assert!(watch.register(dir.path(), &dirs).is_empty());
        {
            // Hold the pump off, so the events of the delete stay unread.
            let _reading = watch.reading.lock_recover();
            std::fs::remove_dir(dir.path().join("d")).unwrap();
            std::fs::create_dir(dir.path().join("d")).unwrap();
            assert!(watch.register(dir.path(), &dirs).is_empty());
        }
        std::fs::write(dir.path().join("d/new.rs"), "x").unwrap();
        let events = watch.settle();
        assert!(
            events.contains(&HostEvent::Touched("d/new.rs".into())),
            "the directory made again is not watched: {events:?}"
        );
        assert_eq!(watch.registered(), 2);
    }

    /// A directory moved to another name is one directory with one watch, and
    /// the name it left gets a watch of its own when it is made again.
    #[test]
    fn a_renamed_directory_and_the_name_it_left_are_both_watched() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("d")).unwrap();
        let mut watch = HostWatch::start(dir.path()).unwrap();
        assert!(
            watch
                .register(dir.path(), &[String::new(), "d".to_string()])
                .is_empty()
        );
        std::fs::rename(dir.path().join("d"), dir.path().join("e")).unwrap();
        std::fs::create_dir(dir.path().join("d")).unwrap();
        let dirs = vec![String::new(), "d".to_string(), "e".to_string()];
        assert!(watch.register(dir.path(), &dirs).is_empty());
        assert_eq!(watch.registered(), 3);
        watch.settle();
        std::fs::write(dir.path().join("d/in_d.rs"), "x").unwrap();
        std::fs::write(dir.path().join("e/in_e.rs"), "x").unwrap();
        let events = watch.settle();
        for path in ["d/in_d.rs", "e/in_e.rs"] {
            assert!(
                events.contains(&HostEvent::Touched(path.into())),
                "{path} is not watched: {events:?}"
            );
        }
    }

    /// A directory that cannot be watched is named rather than passed over.
    #[tokio::test]
    async fn an_unwatchable_directory_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let watch = HostWatch::start(dir.path()).unwrap();
        let failed = watch.register(dir.path(), &["gone".to_string()]);
        assert_eq!(failed.len(), 1);
        assert!(failed[0].contains("gone"), "{failed:?}");
    }
}
