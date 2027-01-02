//! What a program does with a file of the client, as requests to the client and
//! as changes of what is known ([`Tree`]).
//!
//! Nothing here waits in a thread, and nothing touches the disk of the server.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::Duration;

use anyhow::{Context as _, Result as Outcome};
use rustix::io::Errno;
use tokio::io::{BufReader, split};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore, watch};
use tokio::time::{Instant, sleep};
use tracing::{info, warn};
use vmlab_link::conn::{Channel, read_message};

use super::pending::Pending;
use super::remote::{Owner, Remote, RemoteFile, Reply, Result, Turns, of_client};
use super::tree::{Job, Names, ROOT, To, Tree};
use crate::client_files::message::{
    Answer, Attributes, CONTENT, Changes, FileKind, How, Note, Replace, Request, Space, Target,
    Version,
};

/// Content of writes that is on its way for all files together (D3).
const BEHIND: usize = 16 * 1024 * 1024;

/// A file up to this size comes in one piece, while it is opened.
const SMALL: u64 = 64 * 1024;

/// Small files that are read before somebody opens them.
const AHEAD: usize = 32;

/// All small files that are kept.
const KEPT: u64 = 32 * 1024 * 1024;

/// How long the kernel has to open a file again.
const SPARE: Duration = Duration::from_millis(300);

/// How often a question is asked again when the file moved in the meantime.
const TRIES: usize = 8;

/// Linux writes to the disk after about 30 s. What the client had for longer than
/// this before it went away has outlived its new start.
const UNSYNCED: Duration = Duration::from_secs(60);

/// The kernel can get an old answer just after it was told to drop it, so it is
/// told again.
const AGAIN: [Duration; 2] = [Duration::from_millis(20), Duration::from_millis(500)];

/// Tells the kernel to drop something.
pub(super) type Dropper = Box<dyn Fn(&Job) + Send + Sync>;

/// A file or folder for the kernel, and how long it can keep each part.
#[derive(Debug, Clone, Copy)]
pub(super) struct Entry {
    pub number: u64,
    pub attributes: Attributes,
    pub attributes_left: Duration,
    pub name_left: Duration,
}

/// A small file.
struct Content {
    version: Version,
    bytes: Vec<u8>,
}

/// It comes, it is there, or the client did not give it.
type Coming<T> = watch::Receiver<Option<T>>;

async fn arrived<T: Clone>(mut coming: Coming<T>) -> Option<T> {
    let value = coming.wait_for(Option::is_some).await.ok()?;
    value.clone()
}

async fn arrived_or_never<T: Clone>(coming: Option<Coming<T>>) -> Option<T> {
    match coming {
        Some(coming) => arrived(coming).await,
        None => std::future::pending().await,
    }
}

type Opening = Coming<Result<Arc<RemoteFile>>>;

/// An open file of a program.
pub(super) struct Handle {
    pub node: u64,
    can_write: bool,
    /// Each write waits until the client has it.
    must_confirm: bool,
    file: Opening,
    /// Goes up with each open, so that they do not wait for each other in a circle.
    turn: u64,
    /// The errors of the file that this one has reported.
    reported: AtomicU64,
    content: Option<Coming<Option<Arc<Content>>>>,
}

impl Handle {
    async fn file(&self) -> Result<Arc<RemoteFile>> {
        arrived(self.file.clone()).await.unwrap_or(Err(Errno::IO))
    }

    /// The same for the open with this turn. It waits only for those before it: a
    /// later one, or the handle that it is for itself, can wait for this very open.
    async fn file_before(&self, turn: u64) -> Result<Arc<RemoteFile>> {
        if self.turn < turn {
            return self.file().await;
        }
        let present = self.file.borrow().clone();
        present.unwrap_or(Err(Errno::STALE))
    }
}

/// A file that was opened by a name that led to another one just before. The
/// kernel looks the name up again and opens this one then.
struct Spare {
    node: u64,
    attributes: Attributes,
    how: How,
    file: Arc<RemoteFile>,
    until: Instant,
}

struct Slot {
    version: Version,
    content: Coming<Option<Arc<Content>>>,
    size: u64,
    used: u64,
}

/// The small files that were read. The newest stay.
#[derive(Default)]
struct Contents {
    slots: HashMap<u64, Slot>,
    size: u64,
    time: u64,
}

impl Contents {
    fn get(&mut self, file: u64, version: Version) -> Option<Coming<Option<Arc<Content>>>> {
        self.time += 1;
        let slot = self
            .slots
            .get_mut(&file)
            .filter(|slot| slot.version == version)?;
        // The client did not give it: it is asked again.
        if matches!(&*slot.content.borrow(), Some(None))
            || slot.content.has_changed().is_err() && slot.content.borrow().is_none()
        {
            return None;
        }
        slot.used = self.time;
        Some(slot.content.clone())
    }

    fn insert(&mut self, file: u64, slot: Slot) {
        self.size += slot.size;
        if let Some(old) = self.slots.insert(file, slot) {
            self.size -= old.size;
        }
        if self.size <= KEPT {
            return;
        }
        // Half of them at once, so that this is seldom.
        let mut all: Vec<_> = self
            .slots
            .iter()
            .map(|(file, of)| (of.used, *file))
            .collect();
        all.sort_unstable();
        for (_, file) in all {
            if self.size <= KEPT / 2 {
                break;
            }
            if let Some(slot) = self.slots.remove(&file) {
                self.size -= slot.size;
            }
        }
    }
}

pub(super) struct Files {
    pub remote: Arc<Remote>,
    pub pending: Arc<Pending>,
    tree: Mutex<Tree>,
    contents: Mutex<Contents>,
    /// By the name that they were opened with.
    spares: Mutex<HashMap<(u64, OsString), Spare>>,
    /// Files that a program got before the client has opened them, by their turn.
    /// The program can have closed one already.
    late: Mutex<HashMap<u64, Arc<Handle>>>,
    behind: Arc<Semaphore>,
    /// The channel with the messages about changes.
    told: Turns,
    renamed: Notify,
    /// Opens so far.
    turns: AtomicU64,
    pub dropper: OnceLock<Dropper>,
}

/// It moves while this value lives.
struct Moving<'a>(&'a Files);

impl Drop for Moving<'_> {
    fn drop(&mut self) {
        let mut tree = self.0.tree();
        tree.moving -= 1;
        tree.moves += 1;
        drop(tree);
        self.0.renamed.notify_waiters();
    }
}

impl Owner for Files {
    fn path(&self, file: u64) -> Option<PathBuf> {
        self.tree().path(file)
    }

    fn restarted(&self, alive: Instant) {
        // Not until now: a new start can take longer than that.
        let is_lost = |written: Instant| written + UNSYNCED > alive;
        let lost = self.tree().take_unsynced(is_lost);
        for (file, path) in lost {
            let path = path.unwrap_or_default();
            warn!(
                "the client was started again, and the last writes to {} can be lost",
                path.display()
            );
            self.tree().fail(file, Errno::IO);
        }
    }
}

fn unexpected<T>(_: Answer) -> Result<T> {
    Err(Errno::IO)
}

impl Files {
    pub fn new() -> Arc<Self> {
        let files = Arc::new(Self {
            remote: Remote::new(),
            pending: Arc::default(),
            tree: Mutex::new(Tree::new()),
            contents: Mutex::default(),
            spares: Mutex::default(),
            late: Mutex::default(),
            behind: Arc::new(Semaphore::new(BEHIND)),
            told: Turns::new(),
            renamed: Notify::new(),
            turns: AtomicU64::new(0),
            dropper: OnceLock::new(),
        });
        let owner: Arc<dyn Owner> = files.clone();
        let _ = files.remote.owner.set(Arc::downgrade(&owner));
        files
    }

    /// Changes what is known, and has the kernel drop what is wrong after it.
    pub fn change<T>(self: &Arc<Self>, change: impl FnOnce(&mut Tree) -> T) -> T {
        let mut tree = self.tree();
        let result = change(&mut tree);
        let jobs = tree.take_jobs();
        drop(tree);
        self.drop_all(jobs);
        result
    }

    fn tree(&self) -> MutexGuard<'_, Tree> {
        self.tree.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The kernel can hold a folder for as long as a request about it runs, so
    /// this waits in threads of its own.
    fn drop_all(self: &Arc<Self>, jobs: Vec<Job>) {
        if jobs.is_empty() || self.dropper.get().is_none() {
            return;
        }
        for jobs in jobs.chunks(1024) {
            let jobs: Arc<[Job]> = jobs.into();
            let files = Arc::downgrade(self);
            tokio::spawn(async move {
                for pause in [Duration::ZERO, AGAIN[0], AGAIN[1]] {
                    sleep(pause).await;
                    let (jobs, files) = (jobs.clone(), files.clone());
                    let done = tokio::task::spawn_blocking(move || {
                        let files: Option<Arc<Files>> = Weak::upgrade(&files);
                        if let Some(drop) = files.as_ref().and_then(|files| files.dropper.get()) {
                            jobs.iter().for_each(drop);
                        }
                    });
                    let _ = done.await;
                }
            });
        }
    }

    // ---- The messages about changes --------------------------------------

    /// Hears about changes on this channel until it ends or a newer one comes.
    pub async fn listen(self: &Arc<Self>, channel: Channel) {
        let heard = self.told.run(async {
            // Nothing is told between two channels.
            struct Gap<'a>(&'a Arc<Files>);
            impl Drop for Gap<'_> {
                fn drop(&mut self) {
                    self.0.change(|tree| tree.forget(0));
                }
            }
            let _gap = Gap(self);
            self.hear(channel).await
        });
        if let Some(Err(error)) = heard.await {
            info!("the channel for changes has ended: {error:#}");
        }
    }

    async fn hear(self: &Arc<Self>, channel: Channel) -> Outcome<()> {
        let (from, _to) = split(channel);
        let mut from = BufReader::with_capacity(64 * 1024, from);
        while let Some(message) = read_message(&mut from).await? {
            let note = Note::decode(&message).context("the client sent a broken message")?;
            self.change(|tree| match note {
                Note::Era(era) => tree.forget(era),
                Note::Unwatched {
                    order,
                    device,
                    inode,
                } => tree.unwatched(order, device, inode),
                Note::Changed {
                    order,
                    folder,
                    name,
                    now,
                } => tree.told(order, &folder, &name, now),
            });
        }
        Ok(())
    }

    // ---- Names and attributes --------------------------------------------

    /// Asks with the present path, and again when it was renamed in between.
    async fn at<T, F: Future<Output = Result<T>>>(
        &self,
        path: impl Fn(&Tree) -> Option<PathBuf>,
        ask: impl Fn(PathBuf) -> F,
    ) -> Result<T> {
        let mut tries = 0;
        loop {
            let (present, moves) = {
                let tree = self.tree();
                (path(&tree), tree.moves)
            };
            let result = ask(present.ok_or(Errno::STALE)?).await;
            if !matches!(&result, Err(Errno::NOENT | Errno::NOTDIR)) || tries == TRIES {
                return result;
            }
            tries += 1;
            loop {
                let mut renamed = std::pin::pin!(self.renamed.notified());
                renamed.as_mut().enable();
                let (is_moving, is_same) = {
                    let tree = self.tree();
                    (tree.moving > 0, tree.moves == moves)
                };
                if !is_moving && is_same {
                    return result;
                }
                if !is_moving {
                    break;
                }
                renamed.await;
            }
        }
    }

    async fn at_node(&self, node: u64, ask: impl Fn(PathBuf) -> Request) -> Result<Reply> {
        self.at(|tree| tree.path(node), |path| self.remote.ask(ask(path)))
            .await
    }

    async fn at_name(
        &self,
        (parent, name): (u64, &OsStr),
        ask: impl Fn(PathBuf) -> Request,
    ) -> Result<Reply> {
        let path = |tree: &Tree| Some(tree.path(parent)?.join(name));
        self.at(path, |path| self.remote.ask(ask(path))).await
    }

    /// Waits for the writes to this file that began before now.
    async fn written(&self, file: u64) {
        let mut until = None;
        loop {
            let ended = {
                let mut tree = self.tree();
                let Some(node) = tree.node(file) else { return };
                let until = *until.get_or_insert(node.writes.begun());
                if !node.writes.are_active(until) {
                    return;
                }
                // Under the lock, so that no end gets lost.
                let mut ended = Box::pin(node.writes.ended.clone().notified_owned());
                ended.as_mut().enable();
                ended
            };
            ended.await;
        }
    }

    fn entry(&self, node: u64, name_left: Duration) -> Option<Entry> {
        let (attributes, attributes_left) = self.tree().known(node)?;
        Some(Entry {
            number: node,
            attributes,
            attributes_left,
            name_left,
        })
    }

    /// The attributes at this path. An inner error says that it is not there. Both
    /// have the order of that.
    async fn look(&self, path: PathBuf) -> Result<std::result::Result<(Attributes, u64), u64>> {
        let look = Request::Look(Target::Path(path));
        let reply = self.remote.ask_raw(look, Arc::default(), None).await?;
        match reply.answer {
            Answer::Attributes(attributes) => Ok(Ok((attributes, reply.order))),
            Answer::Error(error) => match of_client(error) {
                Errno::NOENT => Ok(Err(reply.order)),
                error => Err(error),
            },
            answer => unexpected(answer),
        }
    }

    /// The name, or `None` when it is not there and the kernel can keep that for
    /// so long.
    pub async fn look_up(
        self: &Arc<Self>,
        parent: u64,
        name: &OsStr,
    ) -> Result<std::result::Result<Entry, Duration>> {
        if let Some(spare) = self.spares().get(&(parent, name.to_owned())) {
            return Ok(Ok(Entry {
                number: spare.node,
                attributes: spare.attributes,
                attributes_left: Duration::ZERO,
                name_left: Duration::ZERO,
            }));
        }
        let mut last = None;
        for _ in 0..TRIES {
            let (to, left) = self.tree().find(parent, name);
            match to {
                To::Gone => return Ok(Err(left)),
                To::Node(node) => {
                    self.written(node).await;
                    if let Some(entry) = self.entry(node, left) {
                        return Ok(Ok(entry));
                    }
                }
                To::Unknown => {}
            }
            // The next names of this folder need no question then.
            if self.tree().should_list(parent) {
                let files = self.clone();
                tokio::spawn(async move { files.fetch_list(parent).await });
            }
            let asked = Instant::now();
            let moves = self.tree().moves;
            let path = |tree: &Tree| Some(tree.path(parent)?.join(name));
            match self.at(path, |path| self.look(path)).await? {
                Ok((attributes, order)) => {
                    let node = self.change(|tree| {
                        let node = tree.learn(attributes, order, asked);
                        tree.bind(parent, name, To::Node(node), order, Some(asked), false);
                        node
                    });
                    last = Some(Entry {
                        number: node,
                        attributes,
                        attributes_left: Duration::ZERO,
                        name_left: Duration::ZERO,
                    });
                }
                Err(order) => {
                    let has_moved = {
                        let tree = self.tree();
                        tree.moves != moves || tree.moving > 0
                    };
                    // Else the folder can have been away and not the name.
                    if !has_moved {
                        self.change(|tree| {
                            tree.bind(parent, name, To::Gone, order, Some(asked), false);
                        });
                    }
                    last = None;
                }
            }
        }
        // It changes faster than it can be asked for, so nobody keeps it.
        Ok(last.ok_or(Duration::ZERO))
    }

    /// The attributes, and how long the kernel can keep them.
    pub async fn attributes(self: &Arc<Self>, node: u64) -> Result<(Attributes, Duration)> {
        let mut last = None;
        for _ in 0..TRIES {
            self.written(node).await;
            if let Some(known) = self.tree().known(node) {
                return Ok(known);
            }
            let asked = Instant::now();
            let handles = self.tree().node(node).map(|node| node.handles());
            let has_name = self.tree().path(node).is_some();
            let reply = if has_name {
                self.at_node(node, |path| Request::Look(Target::Path(path)))
                    .await
            } else {
                // It has lost its last name, so only an open file leads to it.
                let handles = handles.unwrap_or_default();
                let mut reply = None;
                for handle in &handles {
                    if let Ok(file) = handle.file().await {
                        let look = Request::Look(Target::Handle(0));
                        reply = Some(self.remote.ask_file(look, &file).await);
                        break;
                    }
                }
                match (reply, self.tree().node(node)) {
                    (Some(reply), _) => reply,
                    // It was replaced before the client could open it, and only its
                    // content is here (`open`).
                    (None, Some(of)) if handles.iter().any(|of| of.content.is_some()) => {
                        return Ok((of.attributes, Duration::ZERO));
                    }
                    _ => Err(Errno::STALE),
                }
            };
            let reply = match reply {
                // The name is gone or leads to another file since. The list of
                // names is asked again.
                Err(Errno::NOENT) if has_name => {
                    self.lose_name(node);
                    continue;
                }
                reply => reply?,
            };
            let Answer::Attributes(attributes) = reply.answer else {
                return unexpected(reply.answer);
            };
            let found = self.change(|tree| tree.learn(attributes, reply.order, asked));
            if found == node {
                last = Some(attributes);
            } else {
                self.lose_name(node);
            }
        }
        let attributes = last.ok_or(Errno::STALE)?;
        Ok((attributes, Duration::ZERO))
    }

    /// The first name of this node is not right any more.
    fn lose_name(self: &Arc<Self>, node: u64) {
        self.change(|tree| tree.lose_name(node));
    }

    /// Gets the whole list of a folder. A list is good for who has asked for it, even
    /// when it came so late that nobody else can use it. `None` when the client has
    /// another folder with this name now, or when a name in it changes right now.
    async fn fetch_list(self: &Arc<Self>, folder: u64) -> Result<Option<Names>> {
        let asked = Instant::now();
        let reply = self.at_node(folder, Request::List).await?;
        let Answer::Listed(era, own) = reply.answer else {
            return unexpected(reply.answer);
        };
        Ok(self.change(|tree| {
            tree.listed(folder, reply.names, era, own, reply.order, asked)
                .then(|| tree.names(folder))
                .flatten()
        }))
    }

    /// `true` when the kernel can keep the list of this folder.
    pub fn open_folder(&self, folder: u64) -> bool {
        self.tree().open_folder(folder)
    }

    /// The names of a folder, in order.
    pub async fn list(self: &Arc<Self>, folder: u64) -> Result<Names> {
        for _ in 0..TRIES {
            if let Some(names) = self.tree().list(folder) {
                return Ok(names);
            }
            if let Some(names) = self.fetch_list(folder).await? {
                return Ok(names);
            }
        }
        Err(Errno::IO)
    }

    /// The kernel gets this entry of a list. `None` when only the name is known.
    pub fn listed_entry(&self, parent: u64, name: &OsStr, node: u64) -> Option<Entry> {
        let tree = self.tree();
        let (to, name_left) = tree.find(parent, name);
        drop(tree);
        self.entry(node, name_left).filter(|_| to == To::Node(node))
    }

    /// The kernel has this name and this node from now on. Gives how long it can
    /// keep the name.
    pub fn show(&self, parent: u64, name: &OsStr, entry: &Entry) -> Duration {
        let mut tree = self.tree();
        tree.show(entry.number, entry.attributes, (parent, name));
        match entry.name_left.is_zero() || tree.show_name(parent, name) {
            true => entry.name_left,
            false => Duration::ZERO,
        }
    }

    /// The kernel keeps for this long that the name is not there.
    pub fn show_gone(&self, parent: u64, name: &OsStr, left: Duration) -> Duration {
        match left.is_zero() || self.tree().show_name(parent, name) {
            true => left,
            false => Duration::ZERO,
        }
    }

    pub fn hide(&self, node: u64, count: u64) {
        self.tree().hide(node, count);
    }

    // ---- Changes of names ------------------------------------------------

    /// After a request that made something. The kernel gets it.
    fn made(
        self: &Arc<Self>,
        (parent, name): (u64, &OsStr),
        attributes: Attributes,
        order: u64,
        asked: Instant,
    ) -> Entry {
        self.change(|tree| {
            let number = tree.made(attributes, order, asked);
            tree.bind(parent, name, To::Node(number), order, Some(asked), true);
            let known = tree.known(number);
            let (to, name_left) = tree.find(parent, name);
            let is_present = to == To::Node(number);
            Entry {
                number,
                attributes: known.map_or(attributes, |(attributes, _)| attributes),
                attributes_left: known.map_or(Duration::ZERO, |(_, left)| left),
                name_left: if is_present {
                    name_left
                } else {
                    Duration::ZERO
                },
            }
        })
    }

    async fn make(
        self: &Arc<Self>,
        place: (u64, &OsStr),
        ask: impl Fn(PathBuf) -> Request,
    ) -> Result<Entry> {
        let asked = Instant::now();
        let reply = self.at_name(place, ask).await?;
        match reply.answer {
            Answer::Attributes(attributes) => Ok(self.made(place, attributes, reply.order, asked)),
            answer => unexpected(answer),
        }
    }

    pub async fn make_folder(self: &Arc<Self>, place: (u64, &OsStr), mode: u16) -> Result<Entry> {
        self.make(place, |path| Request::MakeFolder { path, mode })
            .await
    }

    pub async fn make_link(self: &Arc<Self>, place: (u64, &OsStr), target: &Path) -> Result<Entry> {
        let target = |path| Request::MakeLink {
            path,
            target: target.to_owned(),
        };
        self.make(place, target).await
    }

    /// Another name for a file.
    pub async fn add_name(self: &Arc<Self>, file: u64, place: (u64, &OsStr)) -> Result<Entry> {
        self.written(file).await;
        let asked = Instant::now();
        let (parent, name) = place;
        let ask = |from| async move {
            let to = self.tree().path(parent).ok_or(Errno::STALE)?.join(name);
            self.remote.ask(Request::AddName { from, to }).await
        };
        let reply = self.at(|tree| tree.path(file), ask).await?;
        match reply.answer {
            Answer::Attributes(attributes) => Ok(self.made(place, attributes, reply.order, asked)),
            answer => unexpected(answer),
        }
    }

    /// The file loses this name now, so what opens it at this moment has to be
    /// done with that first (D11). So has what opens a file below it: the client
    /// would find another file by that path later, and the name would lead there.
    async fn before_loss(&self, parent: u64, name: &OsStr) {
        let late: Vec<_> = self.late().values().cloned().collect();
        let handles = {
            let mut tree = self.tree();
            let mut handles = match tree.find(parent, name).0 {
                To::Node(node) => tree.node(node).map(|node| node.handles()),
                To::Gone | To::Unknown => None,
            }
            .unwrap_or_default();
            let path = tree.path(parent).map(|parent| parent.join(name));
            handles.extend(late.into_iter().filter(|handle| {
                let own = tree.path(handle.node);
                own.zip(path.as_ref())
                    .is_none_or(|(own, path)| own.starts_with(path))
            }));
            handles
        };
        for handle in handles {
            let _ = handle.file().await;
        }
        // One of them can have left it.
        self.spares().remove(&(parent, name.to_owned()));
    }

    pub async fn remove(
        self: &Arc<Self>,
        (parent, name): (u64, &OsStr),
        is_folder: bool,
    ) -> Result<()> {
        self.before_loss(parent, name).await;
        let ask = |path| match is_folder {
            true => Request::RemoveFolder(path),
            false => Request::Remove(path),
        };
        let reply = self.at_name((parent, name), ask).await?;
        let now = Some(Instant::now());
        self.change(|tree| tree.bind(parent, name, To::Gone, reply.order, now, true));
        Ok(())
    }

    pub async fn rename(
        self: &Arc<Self>,
        from: (u64, &OsStr),
        to: (u64, &OsStr),
        replace: Replace,
    ) -> Result<()> {
        self.before_loss(from.0, from.1).await;
        self.before_loss(to.0, to.1).await;
        let moves = self.tree().moves;
        let result = self.rename_once(from, to, replace).await;
        // Only another rename is a reason to try again, and this was one itself.
        match result {
            Err(Errno::NOENT) if self.tree().moves > moves + 1 => {
                self.rename_once(from, to, replace).await
            }
            result => result,
        }
    }

    async fn rename_once(
        self: &Arc<Self>,
        from: (u64, &OsStr),
        to: (u64, &OsStr),
        replace: Replace,
    ) -> Result<()> {
        let (rename, before) = {
            let mut tree = self.tree();
            let path = |(parent, name)| Some(tree.path(parent)?.join::<&OsStr>(name));
            let rename = Request::Rename {
                from: path(from).ok_or(Errno::STALE)?,
                to: path(to).ok_or(Errno::STALE)?,
                replace,
            };
            tree.moving += 1;
            (rename, (tree.leads_to(from), tree.leads_to(to)))
        };
        let _moving = Moving(self);
        let reply = self.remote.ask(rename).await?;
        self.change(|tree| {
            let is_exchange = replace == Replace::Exchange;
            tree.renamed(from, to, before, is_exchange, reply.order);
        });
        Ok(())
    }

    pub async fn read_link(&self, node: u64) -> Result<PathBuf> {
        match self.at_node(node, Request::ReadLink).await?.answer {
            Answer::Link(target) => Ok(target),
            answer => unexpected(answer),
        }
    }

    pub async fn space(&self, node: u64) -> Result<Space> {
        match self.at_node(node, Request::Space).await?.answer {
            Answer::Space(space) => Ok(space),
            answer => unexpected(answer),
        }
    }

    pub async fn sync_folder(&self, node: u64) -> Result<()> {
        self.at_node(node, Request::SyncFolder).await.map(|_| ())
    }

    // ---- Open files ------------------------------------------------------

    fn handle(
        self: &Arc<Self>,
        node: u64,
        how: How,
        must_confirm: bool,
        file: Opening,
        turn: u64,
        content: Option<Coming<Option<Arc<Content>>>>,
    ) -> Arc<Handle> {
        let mut tree = self.tree();
        let of = tree.node(node);
        let handle = Arc::new(Handle {
            node,
            can_write: how.write,
            must_confirm,
            file,
            turn,
            // Errors from before are not for this one.
            reported: AtomicU64::new(of.as_ref().map_or(0, |node| node.writes.failed.0)),
            content,
        });
        if let Some(node) = of {
            if node.handles.len() == node.handles.capacity() {
                node.handles.retain(|handle| handle.strong_count() > 0);
            }
            node.handles.push(Arc::downgrade(&handle));
        }
        handle
    }

    /// Opens a file. `true` when the kernel can keep the content that it has.
    pub async fn open(
        self: &Arc<Self>,
        node: u64,
        how: How,
        must_confirm: bool,
    ) -> Result<(Arc<Handle>, bool)> {
        if how.empty {
            self.written(node).await;
        }
        let is_sure = !how.write && self.tree().is_sure(node);
        let (send, file) = watch::channel(None);
        let turn = self.turns.fetch_add(1, Ordering::Relaxed);
        let work = {
            let files = self.clone();
            async move { files.open_at_client(node, how, turn).await }
        };
        let content = (!how.write).then(|| self.content(node)).flatten();
        let mut opening = tokio::spawn(async move {
            let opened = work.await;
            send.send_replace(Some(opened.clone()));
            opened.map(drop)
        });
        // When the whole content is here before the client has opened the file, the
        // program does not wait. The file is opened all the same, because the
        // content can change and the name can go away.
        let known = async {
            let content = content.clone().filter(|_| is_sure);
            if !matches!(arrived_or_never(content).await, Some(Some(_))) {
                std::future::pending::<()>().await;
            }
        };
        let is_late = tokio::select! {
            biased;
            () = known => true,
            opened = &mut opening => {
                opened.unwrap_or(Err(Errno::IO))?;
                false
            }
        };
        let handle = self.handle(node, how, must_confirm, file, turn, content);
        if is_late {
            self.late().insert(turn, handle.clone());
            let files = self.clone();
            tokio::spawn(async move {
                let _ = opening.await;
                let handle = files.late().remove(&turn);
                handle.into_iter().for_each(|handle| files.release(handle));
            });
        }
        let can_keep = self.tree().open_version(node);
        if is_sure && handle.content.is_some() {
            self.read_ahead(node);
        }
        Ok((handle, can_keep))
    }

    fn spares(&self) -> MutexGuard<'_, HashMap<(u64, OsString), Spare>> {
        self.spares.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn late(&self) -> MutexGuard<'_, HashMap<u64, Arc<Handle>>> {
        self.late.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn open_at_client(
        self: &Arc<Self>,
        node: u64,
        how: How,
        turn: u64,
    ) -> Result<Arc<RemoteFile>> {
        let is_it = |spare: &Spare| spare.node == node && spare.how == how;
        let spare = self.spares().extract_if(|_, spare| is_it(spare)).next();
        if let Some((_, spare)) = spare {
            return Ok(spare.file);
        }
        let place = self.tree().place(node);
        if let Some(place) = &place
            && let Some(file) = self.open_place(node, place, how, turn).await?
        {
            return Ok(file);
        }
        // The kernel can have it by another name than the one that is known.
        let shown = self
            .tree()
            .shown_place(node)
            .filter(|shown| Some(shown) != place.as_ref());
        if let Some(shown) = &shown
            && let Some(file) = self.open_place(node, shown, how, turn).await?
        {
            return Ok(file);
        }
        // The kernel looks the name up again and tries it one more time.
        Err(Errno::STALE)
    }

    /// Opens the file by this name. `None` when the name is gone or leads to another
    /// file by now.
    async fn open_place(
        self: &Arc<Self>,
        node: u64,
        place: &(u64, OsString),
        how: How,
        turn: u64,
    ) -> Result<Option<Arc<RemoteFile>>> {
        let asked = Instant::now();
        let path = |tree: &Tree| Some(tree.path(place.0)?.join(&place.1));
        let opened = self.at(path, |path| self.remote.open(path, how, 0)).await;
        let (file, attributes, order) = match opened {
            Err(Errno::NOENT) => {
                if self.tree().place(node).as_ref() == Some(place) {
                    self.lose_name(node);
                }
                return Ok(None);
            }
            // Another program can still have it open, and that one can do as much.
            Err(Errno::STALE) => {
                let handles = self.tree().node(node).map(|node| node.handles());
                for handle in handles.unwrap_or_default() {
                    if (handle.can_write || !how.write)
                        && let Ok(file) = handle.file_before(turn).await
                        && (file.can_read() || !how.read)
                    {
                        return Ok(Some(file));
                    }
                }
                return Ok(None);
            }
            opened => opened?,
        };
        let found = self.change(|tree| match how.empty {
            true => tree.made(attributes, order, asked),
            false => tree.learn(attributes, order, asked),
        });
        if found == node {
            return Ok(Some(file));
        }
        // Another file has the name now. The kernel finds that one and opens it, and
        // must not be too late for it again.
        self.change(|tree| {
            let to = To::Node(found);
            tree.bind(place.0, &place.1, to, order, Some(asked), false);
        });
        let spare = Spare {
            node: found,
            attributes,
            how,
            file,
            until: Instant::now() + SPARE,
        };
        self.spares().insert(place.clone(), spare);
        let files = self.clone();
        tokio::spawn(async move {
            sleep(SPARE).await;
            let now = Instant::now();
            files.spares().retain(|_, spare| spare.until > now);
        });
        Ok(None)
    }

    /// Makes a file and opens it, or opens the one that is there.
    pub async fn create(
        self: &Arc<Self>,
        place: (u64, &OsStr),
        how: How,
        mode: u16,
        must_confirm: bool,
    ) -> Result<(Entry, Arc<Handle>)> {
        let asked = Instant::now();
        let path = |tree: &Tree| Some(tree.path(place.0)?.join(place.1));
        let ask = |path| self.remote.open(path, how, mode);
        let (file, attributes, order) = self.at(path, ask).await?;
        let entry = if attributes.size == 0 {
            self.made(place, attributes, order, asked)
        } else {
            // It was there, and nobody knew.
            let number = self.change(|tree| {
                let number = tree.learn(attributes, order, asked);
                tree.bind(place.0, place.1, To::Node(number), order, Some(asked), true);
                number
            });
            Entry {
                number,
                attributes,
                attributes_left: Duration::ZERO,
                name_left: Duration::ZERO,
            }
        };
        let (_, file) = watch::channel(Some(Ok(file)));
        let turn = self.turns.fetch_add(1, Ordering::Relaxed);
        let handle = self.handle(entry.number, how, must_confirm, file, turn, None);
        Ok((entry, handle))
    }

    /// The last use of an open file ends. Its writes hold it for themselves.
    pub fn release(&self, handle: Arc<Handle>) {
        let node = handle.node;
        drop(handle);
        self.tree().tidy(node);
    }

    // ---- Small files -----------------------------------------------------

    fn contents(&self) -> MutexGuard<'_, Contents> {
        self.contents.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The whole content of a small file, that comes or is there already.
    fn content(self: &Arc<Self>, node: u64) -> Option<Coming<Option<Arc<Content>>>> {
        let attributes = {
            let mut tree = self.tree();
            let node = tree.node(node)?;
            let is_quiet = !node.writes.are_active(u64::MAX);
            is_quiet.then_some(node.attributes)?
        };
        if attributes.kind != FileKind::File || !(1..=SMALL).contains(&attributes.size) {
            return None;
        }
        let version = attributes.version();
        let mut contents = self.contents();
        if let Some(content) = contents.get(node, version) {
            return Some(content);
        }
        let (send, content) = watch::channel(None);
        let slot = Slot {
            version,
            content: content.clone(),
            size: attributes.size,
            used: contents.time,
        };
        contents.insert(node, slot);
        drop(contents);
        let files = self.clone();
        tokio::spawn(async move {
            let fetched = files.fetch(node).await.map(Arc::new);
            send.send_replace(Some(fetched));
        });
        Some(content)
    }

    async fn fetch(self: &Arc<Self>, node: u64) -> Option<Content> {
        let asked = Instant::now();
        let fetch = |path| Request::Fetch {
            path,
            most: SMALL as u32,
        };
        let reply = self.at_node(node, fetch).await.ok()?;
        let Answer::Fetched(attributes, Some(_)) = reply.answer else {
            return None;
        };
        let found = self.change(|tree| tree.learn(attributes, reply.order, asked));
        (found == node).then(|| Content {
            version: attributes.version(),
            bytes: reply.content,
        })
    }

    /// Reads the next small files, when somebody opens one after the other.
    fn read_ahead(self: &Arc<Self>, node: u64) {
        let next = self.tree().next_files(node, SMALL, AHEAD);
        for node in next {
            let _ = self.content(node);
        }
    }

    // ---- Reading and writing ---------------------------------------------

    pub async fn read(&self, handle: &Handle, offset: u64, length: u32) -> Result<Vec<u8>> {
        self.written(handle.node).await;
        let content = match &handle.content {
            Some(content) => arrived(content.clone()).await.flatten(),
            None => None,
        };
        let part = |content: &Content| {
            let bytes = &content.bytes;
            let start = bytes.len().min(offset as usize);
            let end = bytes.len().min(start + length as usize);
            bytes[start..end].to_vec()
        };
        // Another program or an own write can have changed it since.
        let present = self
            .tree()
            .node(handle.node)
            .map(|of| of.attributes.version());
        if let Some(content) = &content
            && present == Some(content.version)
        {
            return Ok(part(content));
        }
        let file = match (handle.file().await, &content) {
            // It was replaced before the client could open it. This is what it had.
            (Err(Errno::STALE), Some(content)) => return Ok(part(content)),
            (file, _) => file?,
        };
        let mut all = Vec::new();
        // The kernel takes a short answer as the end of the file.
        while all.len() < length as usize {
            let read = Request::Read {
                handle: 0,
                offset: offset.saturating_add(all.len() as u64),
                length: (length - all.len() as u32).min(CONTENT as u32),
            };
            let reply = self.remote.ask_file(read, &file).await?;
            let is_end = reply.content.is_empty();
            match all.is_empty() {
                true => all = reply.content,
                false => all.extend(reply.content),
            }
            if is_end || length as usize <= CONTENT {
                break;
            }
        }
        Ok(all)
    }

    /// Takes the content and says that it is written. What goes wrong after that
    /// comes out at the next `close` or `fsync` (D3, D4). For a program that tells
    /// nobody of an error there, it waits until the client has the content (G8).
    pub async fn write(
        self: &Arc<Self>,
        handle: &Arc<Handle>,
        offset: u64,
        content: Vec<u8>,
        append: bool,
        must_sync: bool,
    ) -> Result<()> {
        let size = content.len().clamp(1, BEHIND) as u32;
        let place = self.behind.clone().acquire_many_owned(size).await;
        let place = place.map_err(|_| Errno::IO)?;
        let begun = self
            .tree()
            .begin_write(handle.node, offset, content.len() as u64, append);
        let number = begun.ok_or(Errno::STALE)?;
        let failures = self.remote.failures();
        let (files, handle2) = (self.clone(), handle.clone());
        let ended = tokio::spawn(async move {
            let result = files
                .write_behind(&handle2, number, offset, content, append, failures, place)
                .await;
            files.release(handle2);
            result
        });
        if handle.must_confirm {
            ended.await.unwrap_or(Err(Errno::IO))?;
        }
        match must_sync {
            true => self.sync(handle, false).await,
            false => Ok(()),
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn write_behind(
        self: &Arc<Self>,
        handle: &Handle,
        number: u64,
        offset: u64,
        content: Vec<u8>,
        append: bool,
        failures: u64,
        _place: OwnedSemaphorePermit,
    ) -> Result<()> {
        // The client runs many requests at once, so an order is made here.
        loop {
            let ended = {
                let mut tree = self.tree();
                let Some(node) = tree.node(handle.node) else {
                    break;
                };
                if !node.writes.must_wait(number) {
                    break;
                }
                let mut ended = Box::pin(node.writes.ended.clone().notified_owned());
                ended.as_mut().enable();
                ended
            };
            ended.await;
        }
        let work = async {
            let file = handle.file().await?;
            // One that it waited for has failed, and this one must not come after
            // the hole (W5).
            if self.remote.failures() != failures {
                return Err(Errno::IO);
            }
            let write = Request::Write {
                handle: 0,
                offset,
                append,
                length: content.len() as u32,
            };
            let reply = self
                .remote
                .ask_with(write, content.into(), Some(file))
                .await?;
            match reply.answer {
                Answer::Written { before, after } => Ok((before, after, reply.order)),
                answer => unexpected(answer),
            }
        };
        let result = work.await;
        if let Err(error) = result {
            let path = self.tree().path(handle.node).unwrap_or_default();
            warn!("a write to {} is lost: {error}", path.display());
        }
        let ended = result.as_ref().map(|_| ()).map_err(|error| *error);
        self.change(|tree| tree.end_write(handle.node, number, result));
        ended
    }

    /// Waits for the writes and reports their errors. A `close` reports them too,
    /// but the next `fsync` still does: a program that starts another one can
    /// close a file without a look at the result.
    pub async fn flush(&self, handle: &Handle, is_sync: bool) -> Result<()> {
        self.written(handle.node).await;
        let (count, error) = match self.tree().node(handle.node) {
            Some(node) => node.writes.failed,
            None => (0, None),
        };
        let reported = match is_sync {
            true => handle.reported.swap(count, Ordering::SeqCst),
            false => handle.reported.load(Ordering::SeqCst),
        };
        match reported == count {
            true => Ok(()),
            false => Err(error.unwrap_or(Errno::IO)),
        }
    }

    pub async fn sync(&self, handle: &Handle, content_only: bool) -> Result<()> {
        self.flush(handle, true).await?;
        let begun = self
            .tree()
            .node(handle.node)
            .map(|node| node.writes.begun());
        let file = handle.file().await?;
        let sync = Request::Sync {
            handle: 0,
            content_only,
        };
        self.remote.ask_file(sync, &file).await?;
        // The client can have been started again while this was on its way.
        self.flush(handle, true).await?;
        if let Some(node) = self.tree().node(handle.node)
            && let Some((written, _)) = node.writes.unsynced
            && Some(written) <= begun
        {
            node.writes.unsynced = None;
        }
        Ok(())
    }

    pub async fn change_attributes(
        self: &Arc<Self>,
        node: u64,
        handle: Option<Arc<Handle>>,
        changes: Changes,
    ) -> Result<(Attributes, Duration)> {
        self.written(node).await;
        // With the open file, also when it has lost its name.
        let mut file = None;
        if self.tree().path(node).is_none() || changes.size.is_some() {
            let others = self.tree().node(node).map(|node| node.handles());
            for handle in handle.into_iter().chain(others.unwrap_or_default()) {
                if (handle.can_write || changes.size.is_none())
                    && let Ok(open) = handle.file().await
                {
                    file = Some(open);
                    break;
                }
            }
        }
        let reply = match file {
            Some(file) => {
                let target = Target::Handle(0);
                self.remote
                    .ask_file(Request::Change { target, changes }, &file)
                    .await?
            }
            None => {
                let change = |path| Request::Change {
                    target: Target::Path(path),
                    changes,
                };
                self.at_node(node, change).await?
            }
        };
        let Answer::Written { before, after } = reply.answer else {
            return unexpected(reply.answer);
        };
        if super::tree::number(&after) != node {
            self.lose_name(node);
            return Err(Errno::STALE);
        }
        Ok(self.change(|tree| {
            tree.changed(node, before, after, reply.order);
            tree.known(node).unwrap_or((after, Duration::ZERO))
        }))
    }

    pub async fn seek(&self, handle: &Handle, offset: u64, hole: bool) -> Result<u64> {
        self.written(handle.node).await;
        let file = handle.file().await?;
        let seek = Request::Seek {
            handle: 0,
            offset,
            hole,
        };
        match self.remote.ask_file(seek, &file).await?.answer {
            Answer::Offset(offset) => Ok(offset),
            answer => unexpected(answer),
        }
    }

    /// The root is made up, so that a look at the mount never waits.
    pub fn is_root(node: u64) -> bool {
        node == ROOT
    }

    #[cfg(test)]
    pub fn count(&self) -> usize {
        self.tree().count()
    }
}
