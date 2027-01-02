//! The file server of the client: it answers the requests of a server on a
//! channel of the kind `files` (F11 to F15).
//!
//! It takes a path apart itself and goes down one folder at a time, each time
//! from the folder that it holds open (D12). So a link is never followed, and
//! one that comes in between while a request runs changes nothing: what was
//! checked is what gets used. What a program opened stays allowed only as long
//! as the list has its path.

use std::collections::{BTreeMap, HashMap};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::IoSlice;
use std::os::fd::{AsFd, AsRawFd as _, OwnedFd};
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result as Outcome, bail, ensure};
use rustix::fs::{
    AtFlags, FileType, Mode, OFlags, RenameFlags, ResolveFlags, SeekFrom, Statx, StatxFlags,
    StatxTimestamp, Timespec, Timestamps, UTIME_NOW, UTIME_OMIT,
};
use rustix::io::{Errno, ReadWriteFlags};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, split};
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinSet;
use tracing::warn;
use vmlab_link::conn::{Channel, read_message, send_message};

use super::list::Right;
use super::message::{
    Answer, Attributes, CONTENT, Changes, FileKind, How, Mark, PATH, Replace, Request, Space,
    Target, Time, When,
};
use super::served::{Served, View};
use super::tree::{Access, Tree};
use super::watch::Watcher;

/// Requests that are worked on at a time. Each one can hold [`CONTENT`].
const AT_ONCE: usize = 16;

/// A part of a list has about this many bytes, far below the limit of a message.
const PART: usize = 64 * 1024;

/// Tries to open a file that others make and remove at the same time.
const OPENS: usize = 8;

type Result<T> = std::result::Result<T, Errno>;

/// Answers that are kept for a server that does not say that it has them.
const KEPT: usize = 1 << 16;

/// Answers on this channel until the server ends it. The open files and the
/// answers that did not arrive stay for the next channel (D5).
pub(crate) async fn serve(channel: Channel, files: Arc<FileServer>) -> Outcome<()> {
    let (mut from, to) = split(channel);
    let to = Arc::new(tokio::sync::Mutex::new(to));
    let mut running = JoinSet::new();
    let Some(message) = read_message(&mut from).await? else {
        return Ok(());
    };
    let Some((number, _, Request::Begin { session, given_up })) = Request::decode(&message) else {
        bail!("the server did not begin the session");
    };
    {
        // Work of the last channel can still run. After it, all answers are kept.
        let _all = files.places.acquire_many(AT_ONCE as u32).await?;
        let answer = files.begin(session, &given_up);
        let message = answer.encode(number, files.clock.load(Ordering::SeqCst));
        send_message(&mut *to.lock().await, &message).await?;
    }
    // When this ends early, the channel is dropped, which ends it on both sides.
    loop {
        // First a place, so that no more content is taken than there is room for.
        let place = Arc::new(files.places.clone().acquire_owned().await?);
        while let Some(done) = running.try_join_next() {
            done.context("a request has failed")?;
        }
        let Some(message) = read_message(&mut from).await? else {
            break;
        };
        let (number, oldest, request) =
            Request::decode(&message).context("the server sent a broken request")?;
        ensure!(
            !matches!(request, Request::Begin { .. }),
            "the server began a session twice"
        );
        ensure!(
            files.forget_answers(oldest) < KEPT,
            "the server does not say which answers it has"
        );
        let mut content = vec![0; request.content()];
        from.read_exact(&mut content).await?;
        let (send, mut answers) = mpsc::channel::<Reply>(1);
        let files = files.clone();
        let place_of_work = place.clone();
        let work = tokio::task::spawn_blocking(move || {
            // To the end of the work, also when the channel ends before.
            let _place = place_of_work;
            files.answer_once(number, request, &content, &mut |reply| {
                send.blocking_send(reply).is_ok()
            });
        });
        let to = to.clone();
        running.spawn(async move {
            // Until the answer is out, or the answers for a server that does not
            // take them would fill the memory.
            let _place = place;
            while let Some(reply) = answers.recv().await {
                let mut to = to.lock().await;
                let sent = async {
                    send_message(&mut *to, &reply.answer.encode(number, reply.order)).await?;
                    to.write_all(&reply.content).await
                };
                // The reader finds out that the channel is gone.
                if sent.await.is_err() {
                    break;
                }
            }
            drop(answers);
            if let Err(error) = work.await {
                warn!("a request of the server has failed: {error}");
            }
        });
    }
    while running.join_next().await.is_some() {}
    to.lock().await.shutdown().await?;
    Ok(())
}

/// An answer and the content that follows it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Reply {
    pub answer: Answer,
    /// [`Answer::encode`] has it.
    pub order: u64,
    pub content: Vec<u8>,
}

impl From<Answer> for Reply {
    fn from(answer: Answer) -> Self {
        Self {
            answer,
            order: 0,
            content: Vec::new(),
        }
    }
}

/// An open file. `path` is where it was found.
struct Open {
    file: File,
    path: PathBuf,
    how: How,
}

#[derive(Default)]
struct Handles {
    last: u64,
    open: HashMap<u64, Arc<Open>>,
}

/// What the server gets again when a channel ends (D5).
#[derive(Default)]
struct Session {
    id: Option<Mark>,
    /// The answers to changes that the server may not have, with their order.
    kept: BTreeMap<u64, (u64, Answer)>,
}

/// Writes to one file go one after the other, so that each one knows what was
/// there before it. Files share these locks.
const LOCKS: usize = 64;

/// The files of the client for one server, over all channels of one run of the
/// client program.
pub(crate) struct FileServer {
    pub(super) served: Arc<Served>,
    handles: Mutex<Handles>,
    most: usize,
    session: Mutex<Session>,
    places: Arc<Semaphore>,
    locks: [Mutex<()>; LOCKS],
    /// Changes hold it to read. Who looks for a change message holds it to
    /// write, so the message is from before or after each change, and the clock
    /// says which.
    pub(super) order: RwLock<()>,
    /// It goes forward with each change and each change message. What was read at
    /// a later time is newer (D10).
    pub(super) clock: AtomicU64,
    pub(crate) watcher: Watcher,
    /// While a test sets it, each open waits.
    #[cfg(test)]
    pub(crate) holds_opens: std::sync::atomic::AtomicBool,
    boot: Mark,
    wait: Duration,
}

impl FileServer {
    /// `wait` is how long the server waits for this machine when it is away (W4).
    #[cfg(any(test, fuzzing))]
    pub fn new(served: Arc<Served>, wait: Duration) -> Self {
        Self::sharing(served, wait, Arc::default())
    }

    /// `watches` counts the watched folders of all servers of this program (F16).
    pub fn sharing(served: Arc<Served>, wait: Duration, watches: Arc<AtomicU64>) -> Self {
        // The other half is for all else that this program does.
        let limit = rustix::process::getrlimit(rustix::process::Resource::Nofile);
        let most = limit.current.unwrap_or(1 << 16) / 2;
        // Later than all times of the program before this one.
        let clock = SystemTime::now().duration_since(UNIX_EPOCH);
        Self {
            served,
            handles: Mutex::default(),
            most: most.min(1 << 16) as usize,
            session: Mutex::default(),
            places: Arc::new(Semaphore::new(AT_ONCE)),
            locks: [const { Mutex::new(()) }; LOCKS],
            order: RwLock::new(()),
            clock: AtomicU64::new(clock.map_or(1, |clock| clock.as_nanos() as u64)),
            watcher: Watcher::new(watches),
            #[cfg(test)]
            holds_opens: std::sync::atomic::AtomicBool::new(false),
            boot: boot(),
            wait,
        }
    }

    /// As after a new start of this machine.
    #[cfg(test)]
    pub fn with_boot(mut self, boot: Mark) -> Self {
        self.boot = boot;
        self
    }

    /// The next time of the clock.
    pub(super) fn tick(&self) -> u64 {
        self.clock.fetch_add(1, Ordering::SeqCst) + 1
    }

    fn session(&self) -> MutexGuard<'_, Session> {
        self.session.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Goes on with this session, or starts it when it is another one than the
    /// last. No other request runs now.
    pub(super) fn begin(&self, id: Mark, given_up: &[u64]) -> Answer {
        let mut session = self.session();
        let is_known = session.id == Some(id);
        if !is_known {
            *session = Session {
                id: Some(id),
                kept: BTreeMap::new(),
            };
            self.lock().open.clear();
        }
        for number in given_up {
            if let Some((_, Answer::Opened(handle, _))) = session.kept.remove(number) {
                self.lock().open.remove(&handle);
            }
        }
        Answer::Begun {
            is_known,
            boot: self.boot,
            wait: self.wait.as_secs().min(u16::MAX.into()) as u16,
        }
    }

    /// The server has all answers before this one. Gives the number of the kept
    /// ones.
    fn forget_answers(&self, oldest: u64) -> usize {
        let mut session = self.session();
        while session
            .kept
            .first_key_value()
            .is_some_and(|(number, _)| *number < oldest)
        {
            session.kept.pop_first();
        }
        session.kept.len()
    }

    /// As [`FileServer::answer`], but a change that has run already only gets its
    /// answer again.
    pub(super) fn answer_once(
        &self,
        number: u64,
        request: Request,
        content: &[u8],
        send: &mut dyn FnMut(Reply) -> bool,
    ) {
        if !request.is_change() {
            return self.answer(request, content, send);
        }
        let kept = self.session().kept.get(&number).cloned();
        if let Some((order, answer)) = kept {
            let mut reply = Reply::from(answer);
            reply.order = order;
            send(reply);
            return;
        }
        self.answer(request, content, &mut |reply| {
            let kept = (reply.order, reply.answer.clone());
            // Before it goes out, because it can get lost on its way.
            self.session().kept.insert(number, kept);
            send(reply)
        });
    }

    /// Does what the request asks for. `send` gets each answer, and says with
    /// `false` that nobody wants more.
    pub fn answer(&self, request: Request, content: &[u8], send: &mut dyn FnMut(Reply) -> bool) {
        let gate = request
            .is_change()
            .then(|| self.order.read().unwrap_or_else(PoisonError::into_inner));
        let start = self.clock.load(Ordering::SeqCst);
        let mut order = None;
        // The server waits for the answer for ever, so a panic is one too.
        let done = catch_unwind(AssertUnwindSafe(|| {
            self.run(request, content, &mut order, send)
        }));
        let mut last = match done.unwrap_or(Err(Errno::IO)) {
            Ok(reply) => reply,
            Err(error) => Answer::Error(error.raw_os_error() as u16).into(),
        };
        last.order = order.unwrap_or_else(|| match gate {
            Some(_) => self.tick(),
            None => start,
        });
        drop(gate);
        send(last);
    }

    /// Runs a change of an open file that no other one may come into.
    fn change_file(
        &self,
        file: impl AsFd + Copy,
        order: &mut Option<u64>,
        change: impl FnOnce() -> Result<()>,
    ) -> Result<Answer> {
        let before = about(file)?;
        let lock = &self.locks[before.stx_ino as usize % LOCKS];
        let _lock = lock.lock().unwrap_or_else(PoisonError::into_inner);
        let before = attributes(file)?;
        let done = change();
        *order = Some(self.tick());
        done?;
        Ok(Answer::Written {
            before: before.version(),
            after: attributes(file)?,
        })
    }

    /// The last answer.
    fn run(
        &self,
        request: Request,
        content: &[u8],
        order: &mut Option<u64>,
        send: &mut dyn FnMut(Reply) -> bool,
    ) -> Result<Reply> {
        // One view for the whole request, so that it cannot change in between.
        let view = self.served.view();
        let view = &*view;
        let done = |()| Answer::Done;
        let answer = match request {
            Request::Allowed => {
                self.allowed(view, send);
                Answer::Done
            }
            Request::Release { lab, stamp } => {
                self.served.release(&lab, stamp).map_err(|error| {
                    warn!("cannot let go of the files of a lab: {error:#}");
                    Errno::IO
                })?;
                Answer::Done
            }
            Request::Look(Target::Path(path)) => Answer::Attributes(look(view, &path)?),
            Request::Look(Target::Handle(handle)) => {
                Answer::Attributes(attributes(&self.open(view, handle)?.file)?)
            }
            Request::List(path) => {
                let (era, folder) = list(view, &path, &self.watcher, &self.clock, order, send)?;
                Answer::Listed(era, folder)
            }
            Request::ReadLink(path) => Answer::Link(read_link(view, &path)?),
            Request::Open { path, how, mode } => {
                #[cfg(test)]
                while self.holds_opens.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                let (path, file) = open(view, &path, how, mode)?;
                // Before the attributes, or a write in between would seem older.
                *order = Some(self.tick());
                let attributes = attributes(&file)?;
                Answer::Opened(self.keep(Open { file, path, how })?, attributes)
            }
            Request::Read {
                handle,
                offset,
                length,
            } => {
                let open = self.open(view, handle)?;
                allow(open.how.read, Errno::BADF)?;
                let content = read(&open.file, offset, length as usize)?;
                return Ok(Reply {
                    answer: Answer::Content(content.len() as u32),
                    order: 0,
                    content,
                });
            }
            Request::Write {
                handle,
                offset,
                append,
                ..
            } => {
                let open = self.open_to_write(view, handle)?;
                self.change_file(&open.file, order, || {
                    write(&open.file, content, offset, append)
                })?
            }
            Request::Close(handle) => {
                let open = self.lock().open.remove(&handle).ok_or(Errno::BADF)?;
                // Another request can still use it, and then it closes later.
                if let Some(open) = Arc::into_inner(open) {
                    nix::unistd::close(open.file)
                        .map_err(|error| Errno::from_raw_os_error(error as i32))?;
                }
                Answer::Done
            }
            Request::Sync {
                handle,
                content_only,
            } => {
                let file = &self.open(view, handle)?.file;
                let done_now = match content_only {
                    true => rustix::fs::fdatasync(file),
                    false => rustix::fs::fsync(file),
                };
                done_now.map(done)?
            }
            Request::SyncFolder(path) => {
                let folder = existing(view, &path)?;
                folder.right()?;
                let folder = folder.reopen(OFlags::RDONLY | OFlags::DIRECTORY)?;
                rustix::fs::fsync(folder).map(done)?
            }
            Request::Fetch { path, most } => return fetch(view, &path, most as usize),
            Request::MakeFolder { path, mode } => {
                let new = place_for_new(view, &path)?;
                rustix::fs::mkdirat(&new.folder, &new.name, new_mode(mode))?;
                Answer::Attributes(new.look()?)
            }
            Request::MakeLink { path, target } => {
                let new = place_for_other(view, &path)?;
                rustix::fs::symlinkat(&target, &new.folder, &new.name)?;
                Answer::Attributes(new.look()?)
            }
            Request::AddName { from, to } => {
                let from = existing(view, &from)?;
                // Another name in a folder with the right to write would take
                // away the protection of this one.
                from.to_write()?;
                allow(from.kind() == FileKind::File, Errno::ACCESS)?;
                let new = place_for_other(view, &to)?;
                let old = own_path(&from.node.0);
                let follow = AtFlags::SYMLINK_FOLLOW;
                rustix::fs::linkat(rustix::fs::CWD, &old, &new.folder, &new.name, follow)?;
                // As for an open: another program can write to the file.
                *order = Some(self.tick());
                Answer::Attributes(new.look()?)
            }
            Request::Remove(path) => {
                let old = existing(view, &path)?;
                old.to_move(view)?;
                rustix::fs::unlinkat(&old.folder, &old.name, AtFlags::empty()).map(done)?
            }
            Request::RemoveFolder(path) => {
                let old = existing(view, &path)?;
                old.to_move(view)?;
                rustix::fs::unlinkat(&old.folder, &old.name, AtFlags::REMOVEDIR).map(done)?
            }
            Request::Rename { from, to, replace } => rename(view, &from, &to, replace).map(done)?,
            Request::Change { target, changes } => match target {
                Target::Path(path) => {
                    let found = existing(view, &path)?;
                    found.to_write()?;
                    let size = |size| {
                        allow(found.kind() == FileKind::File, Errno::INVAL)?;
                        rustix::fs::ftruncate(found.reopen(OFlags::WRONLY)?, size)
                    };
                    self.change_file(&found.node.0, order, || {
                        change(&found.node.0, found.kind(), changes, size)
                    })?
                }
                Target::Handle(handle) => {
                    let open = self.open(view, handle)?;
                    may_write(&view.tree, &open.path)?;
                    let size = |size| {
                        allow(open.how.write, Errno::INVAL)?;
                        rustix::fs::ftruncate(&open.file, size)
                    };
                    self.change_file(&open.file, order, || {
                        change(&open.file, FileKind::File, changes, size)
                    })?
                }
            },
            Request::Space(path) => {
                let space = rustix::fs::fstatvfs(&find(view, &path)?.node()?.node.0)?;
                Answer::Space(Space {
                    block: space.f_frsize,
                    blocks: space.f_blocks,
                    free: space.f_bfree,
                    available: space.f_bavail,
                    files: space.f_files,
                    free_files: space.f_ffree,
                })
            }
            Request::Seek {
                handle,
                offset,
                hole,
            } => {
                let open = self.open(view, handle)?;
                allow(offset <= i64::MAX as u64, Errno::INVAL)?;
                let to = match hole {
                    true => SeekFrom::Hole(offset),
                    false => SeekFrom::Data(offset),
                };
                // Nothing else uses the position of the file.
                Answer::Offset(rustix::fs::seek(&open.file, to)?)
            }
            // Only the first one of a channel is right.
            Request::Begin { .. } => return Err(Errno::INVAL),
        };
        Ok(answer.into())
    }

    fn lock(&self) -> MutexGuard<'_, Handles> {
        self.handles.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn keep(&self, open: Open) -> Result<u64> {
        let mut handles = self.lock();
        allow(handles.open.len() < self.most, Errno::NFILE)?;
        handles.last += 1;
        let handle = handles.last;
        handles.open.insert(handle, Arc::new(open));
        Ok(handle)
    }

    /// The open file, when the list still has its path (F11).
    fn open(&self, view: &View, handle: u64) -> Result<Arc<Open>> {
        let open = self.lock().open.get(&handle).cloned().ok_or(Errno::BADF)?;
        match view.tree.access(&open.path) {
            Access::Allowed(_) => Ok(open),
            _ => Err(Errno::ACCESS),
        }
    }

    fn open_to_write(&self, view: &View, handle: u64) -> Result<Arc<Open>> {
        let open = self.open(view, handle)?;
        allow(open.how.write, Errno::BADF)?;
        may_write(&view.tree, &open.path)?;
        Ok(open)
    }

    fn allowed(&self, view: &View, send: &mut dyn FnMut(Reply) -> bool) {
        for (folder, lab) in &view.labs.labs {
            let paths: Vec<_> = lab.list.paths.iter().collect();
            for paths in paths.chunks(PART / PATH) {
                let paths = paths.iter().map(|(path, of)| ((*path).clone(), of.right));
                let part = Answer::Allowed {
                    lab: folder.clone(),
                    stamp: lab.stamp,
                    home: lab.list.home.clone(),
                    paths: paths.collect(),
                };
                if !send(part.into()) {
                    return;
                }
            }
        }
    }
}

fn allow(is_allowed: bool, error: Errno) -> Result<()> {
    if is_allowed { Ok(()) } else { Err(error) }
}

fn may_write(tree: &Tree, path: &Path) -> Result<()> {
    allow(
        tree.access(path) == Access::Allowed(Right::Write),
        Errno::ACCESS,
    )
}

// ---- Finding a path ------------------------------------------------------

type Node = (OwnedFd, Statx);

/// A path of a request, as it was found. The folder and the node are held open,
/// without the right to read or write them.
struct Found<'a, N = Option<Node>> {
    folder: OwnedFd,
    name: OsString,
    /// The path as the list has it.
    path: PathBuf,
    access: Access<'a>,
    node: N,
}

const HELD: OFlags = OFlags::PATH.union(OFlags::CLOEXEC);

/// One name in a folder that is open, without following a link.
fn step(folder: &OwnedFd, name: &OsStr, flags: OFlags) -> Result<Node> {
    let flags = HELD | OFlags::NOFOLLOW | flags;
    let resolve = ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_MAGICLINKS;
    let node = rustix::fs::openat2(folder, name, flags, Mode::empty(), resolve)?;
    let about = about(&node)?;
    Ok((node, about))
}

fn about(file: impl AsFd) -> Result<Statx> {
    rustix::fs::statx(
        file,
        "",
        AtFlags::EMPTY_PATH,
        StatxFlags::BASIC_STATS | StatxFlags::BTIME,
    )
}

fn about_name(folder: impl AsFd, name: &OsStr) -> Result<Statx> {
    rustix::fs::statx(
        folder,
        name,
        AtFlags::SYMLINK_NOFOLLOW | AtFlags::NO_AUTOMOUNT,
        StatxFlags::BASIC_STATS | StatxFlags::BTIME,
    )
}

/// Which file it is.
fn id(of: &Statx) -> (u64, u64) {
    let device = rustix::fs::makedev(of.stx_dev_major, of.stx_dev_minor);
    (device, of.stx_ino)
}

fn kind(of: &Statx) -> FileKind {
    match FileType::from_raw_mode(of.stx_mode.into()) {
        FileType::RegularFile => FileKind::File,
        FileType::Directory => FileKind::Folder,
        FileType::Symlink => FileKind::Link,
        FileType::Socket => FileKind::Socket,
        FileType::Fifo => FileKind::Pipe,
        FileType::BlockDevice => FileKind::BlockDevice,
        // Nothing else is there on Linux. It is not opened either.
        _ => FileKind::CharacterDevice,
    }
}

/// The path of this entry as the list has it. A file system can know one entry
/// by more than one name, as the Windows drive in WSL does (`Data`, `data` and
/// `DATA~1`). Else another spelling would get past a right or to a hidden
/// folder.
fn place(view: &View, folder: &OwnedFd, at: &Path, name: &OsStr, of: &Statx) -> Result<PathBuf> {
    allow(!view.hidden.contains(&id(of)), Errno::ACCESS)?;
    let mut names = view.tree.names(at);
    let is_listed = view.tree.names(at).any(|listed| listed == name);
    let is_same =
        |listed: &&OsStr| about_name(folder, listed).is_ok_and(|other| id(&other) == id(of));
    let listed = if is_listed { None } else { names.find(is_same) };
    Ok(at.join(listed.unwrap_or(name)))
}

fn find<'a>(view: &'a View, path: &Path) -> Result<Found<'a>> {
    let bytes = path.as_os_str().as_bytes();
    allow(bytes.len() <= PATH, Errno::NAMETOOLONG)?;
    allow(
        bytes.first() == Some(&b'/') && !bytes.contains(&0),
        Errno::INVAL,
    )?;
    // Before anything on the disk is touched.
    let refused = |access| match access {
        Access::Refused => Err(Errno::ACCESS),
        Access::Missing => Err(Errno::NOENT),
        access => Ok(access),
    };
    refused(view.tree.access(path))?;

    let root = || rustix::fs::open("/", HELD | OFlags::DIRECTORY, Mode::empty());
    let mut found = Found {
        folder: root()?,
        name: OsString::new(),
        path: PathBuf::from("/"),
        access: view.tree.access(Path::new("/")),
        node: None,
    };
    if bytes == b"/" {
        let node = root()?;
        let about = about(&node)?;
        found.node = Some((node, about));
        return Ok(found);
    }
    let names: Vec<&[u8]> = bytes[1..].split(|byte| *byte == b'/').collect();
    let is_name = |name: &&[u8]| !matches!(name, [] | [b'.'] | [b'.', b'.']);
    allow(names.iter().all(is_name), Errno::INVAL)?;
    let (last, way) = names.split_last().expect("it has a part");
    for name in way {
        let name = OsStr::from_bytes(name);
        // As a folder, so that one that is mounted at its first use gets mounted.
        let (node, about) = match step(&found.folder, name, OFlags::DIRECTORY) {
            // The kernel of the server has followed all links before it asks.
            Err(Errno::NOTDIR | Errno::LOOP)
                if about_name(&found.folder, name).is_ok_and(|of| kind(&of) == FileKind::Link) =>
            {
                return Err(Errno::ACCESS);
            }
            node => node?,
        };
        found.path = place(view, &found.folder, &found.path, name, &about)?;
        found.folder = node;
    }
    found.name = OsStr::from_bytes(last).to_owned();
    match step(&found.folder, &found.name, OFlags::empty()) {
        Ok((node, about)) => {
            found.path = place(view, &found.folder, &found.path, &found.name, &about)?;
            found.node = Some((node, about));
        }
        Err(Errno::NOENT) => found.path.push(&found.name),
        Err(error) => return Err(error),
    }
    found.access = refused(view.tree.access(&found.path))?;
    match (&found.node, found.access) {
        // It was a folder when the list was made.
        (Some((_, about)), Access::Way) => {
            allow(kind(about) == FileKind::Folder, Errno::ACCESS)?;
        }
        (Some((node, about)), Access::Link(target)) => {
            let is_same = kind(about) == FileKind::Link && target_of(node)? == target;
            allow(is_same, Errno::ACCESS)?;
        }
        _ => {}
    }
    Ok(found)
}

fn existing<'a>(view: &'a View, path: &Path) -> Result<Found<'a, Node>> {
    find(view, path)?.node()
}

/// Only a folder may come to a place that has a path of its own or is above one.
/// A link there would lead that path to another place.
fn place_for_other<'a>(view: &'a View, path: &Path) -> Result<Found<'a>> {
    let found = place_for_new(view, path)?;
    found.to_move(view)?;
    Ok(found)
}

/// The place of something that is not there yet.
fn place_for_new<'a>(view: &'a View, path: &Path) -> Result<Found<'a>> {
    let found = find(view, path)?;
    found.to_write()?;
    allow(found.node.is_none(), Errno::EXIST)?;
    found.is_no_other_spelling(&view.tree)?;
    // By another path not even a folder: what comes below it could not be told
    // from any other.
    allow(
        view.tree.is_fixed(&found.path) || !found.is_above_own(view)?,
        Errno::ACCESS,
    )?;
    Ok(found)
}

impl<'a, N> Found<'a, N> {
    fn right(&self) -> Result<Right> {
        match self.access {
            Access::Allowed(right) => Ok(right),
            _ => Err(Errno::ACCESS),
        }
    }

    fn to_write(&self) -> Result<()> {
        allow(self.right()? == Right::Write, Errno::ACCESS)
    }

    /// To take it away from its name, or to put something else there.
    fn to_move(&self, view: &View) -> Result<()> {
        self.to_write()?;
        let is_fixed = view.tree.is_fixed(&self.path) || self.is_above_own(view)?;
        allow(!is_fixed, Errno::ACCESS)
    }

    /// Also by another path than the list has, such as a second mount.
    fn is_above_own(&self, view: &View) -> Result<bool> {
        let folder = id(&about(&self.folder)?);
        let node = match about_name(&self.folder, &self.name) {
            Err(Errno::NOENT) => None,
            node => Some(id(&node?)),
        };
        Ok(view.is_above_own(folder, &self.name, node))
    }

    /// A new entry must not become a listed one that is not there yet, on a file
    /// system that does not tell `Data` and `data` apart.
    fn is_no_other_spelling(&self, tree: &Tree) -> Result<()> {
        let folded = |name: &OsStr| name.to_string_lossy().to_lowercase();
        let folder = self.path.parent().unwrap_or(&self.path);
        let is_other = tree.names(folder).any(|listed| {
            listed != self.name
                && folded(listed) == folded(&self.name)
                && about_name(&self.folder, listed).is_err()
        });
        allow(!is_other, Errno::ACCESS)
    }

    /// The attributes of an entry that was just made.
    fn look(&self) -> Result<Attributes> {
        Ok(attributes_of(&about_name(&self.folder, &self.name)?))
    }
}

impl<'a> Found<'a> {
    fn node(self) -> Result<Found<'a, Node>> {
        Ok(Found {
            folder: self.folder,
            name: self.name,
            path: self.path,
            access: self.access,
            node: self.node.ok_or(Errno::NOENT)?,
        })
    }
}

impl Found<'_, Node> {
    fn kind(&self) -> FileKind {
        kind(&self.node.1)
    }

    /// Opens what was found, whatever has its name by now.
    fn reopen(&self, flags: OFlags) -> Result<OwnedFd> {
        let flags = flags | OFlags::CLOEXEC | OFlags::NOCTTY;
        rustix::fs::open(own_path(&self.node.0), flags, Mode::empty())
    }

    /// Opens a normal file, and nothing else (F13).
    fn reopen_file(&self, flags: OFlags) -> Result<File> {
        self.right()?;
        match self.kind() {
            FileKind::File => Ok(self.reopen(flags)?.into()),
            FileKind::Folder => Err(Errno::ISDIR),
            FileKind::Link => Err(Errno::LOOP),
            _ => Err(Errno::ACCESS),
        }
    }
}

/// Another one after each start of this machine.
fn boot() -> Mark {
    let text = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap_or_default();
    let digits = hex::decode(text.trim().replace('-', "")).unwrap_or_default();
    digits.try_into().unwrap_or_default()
}

/// The path that leads to this very file.
pub(super) fn own_path(file: &OwnedFd) -> String {
    format!("/proc/self/fd/{}", file.as_raw_fd())
}

// ---- The work ------------------------------------------------------------

fn time(of: StatxTimestamp) -> Time {
    Time {
        seconds: of.tv_sec,
        nanoseconds: of.tv_nsec,
    }
}

fn attributes_of(of: &Statx) -> Attributes {
    let (device, inode) = id(of);
    let has_created = of.stx_mask & StatxFlags::BTIME.bits() != 0;
    Attributes {
        kind: kind(of),
        mode: of.stx_mode & 0o7777,
        links: of.stx_nlink,
        size: of.stx_size,
        blocks: of.stx_blocks,
        device,
        inode,
        accessed: time(of.stx_atime),
        modified: time(of.stx_mtime),
        changed: time(of.stx_ctime),
        created: if has_created {
            time(of.stx_btime)
        } else {
            Time::default()
        },
    }
}

fn attributes(file: impl AsFd) -> Result<Attributes> {
    Ok(attributes_of(&about(file)?))
}

fn way_attributes(of: &Statx) -> Attributes {
    let all = attributes_of(of);
    Attributes {
        mode: all.mode & !0o222,
        ..all
    }
}

pub(super) fn look(view: &View, path: &Path) -> Result<Attributes> {
    let found = existing(view, path)?;
    Ok(match found.access {
        Access::Way => way_attributes(&found.node.1),
        _ => attributes_of(&found.node.1),
    })
}

fn target_of(link: &OwnedFd) -> Result<PathBuf> {
    let target = rustix::fs::readlinkat(link, "", Vec::new())?;
    Ok(OsString::from_vec(target.into_bytes()).into())
}

fn read_link(view: &View, path: &Path) -> Result<PathBuf> {
    let found = existing(view, path)?;
    allow(found.kind() == FileKind::Link, Errno::INVAL)?;
    target_of(&found.node.0)
}

/// Sends the entries of a folder in parts. An error in the middle is the answer
/// to the whole request, so a short list never looks like a full one (F14). The
/// folder is watched before it is read (D1), and the result says in which era.
fn list(
    view: &View,
    path: &Path,
    watcher: &Watcher,
    clock: &AtomicU64,
    order: &mut Option<u64>,
    send: &mut dyn FnMut(Reply) -> bool,
) -> Result<(u64, Attributes)> {
    let folder = existing(view, path)?;
    allow(folder.kind() == FileKind::Folder, Errno::NOTDIR)?;
    if folder.access != Access::Way {
        folder.right()?;
    }
    // As the server knows it. Its messages have to name it the same.
    let (era, at) = watcher.watch(path, &folder.node.0, clock);
    *order = Some(at);
    let own = about(&folder.node.0)?;
    let own = match folder.access {
        Access::Way => way_attributes(&own),
        _ => attributes_of(&own),
    };
    let mut part = Vec::new();
    let mut size = 0;
    let mut add = |name: OsString, attributes| {
        size += name.len() + 100;
        part.push((name, attributes));
        if size < PART {
            return true;
        }
        size = 0;
        send(Answer::Names(std::mem::take(&mut part)).into())
    };
    if folder.access == Access::Way {
        for name in view.tree.names(&folder.path) {
            match look(view, &folder.path.join(name)) {
                Ok(attributes) => {
                    if !add(name.to_owned(), attributes) {
                        return Ok((era, own));
                    }
                }
                // Hidden, not there, or not what it was.
                Err(Errno::ACCESS | Errno::NOENT) => {}
                Err(error) => return Err(error),
            }
        }
    } else {
        // Another spelling of a hidden name shows by its number.
        let is_hidden = |name: &&OsStr| view.tree.hidden.contains(&folder.path.join(name));
        let hidden = view.tree.names(&folder.path).filter(is_hidden);
        let hidden: Vec<_> = hidden
            .filter_map(|name| Some(id(&about_name(&folder.node.0, name).ok()?)))
            .collect();
        let entries = folder.reopen(OFlags::RDONLY | OFlags::DIRECTORY)?;
        let mut entries = rustix::fs::Dir::new(entries)?;
        while let Some(entry) = entries.read() {
            let entry = entry?;
            let name = OsStr::from_bytes(entry.file_name().to_bytes());
            if name == "." || name == ".." {
                continue;
            }
            let about = match about_name(entries.fd()?, name) {
                // It was removed since.
                Err(Errno::NOENT) => continue,
                about => about?,
            };
            if hidden.contains(&id(&about)) || view.hidden.contains(&id(&about)) {
                continue;
            }
            if !add(name.to_owned(), attributes_of(&about)) {
                return Ok((era, own));
            }
        }
    }
    if !part.is_empty() {
        send(Answer::Names(part).into());
    }
    Ok((era, own))
}

/// The rights of something new. The umask of this program takes its part, as for
/// a local command (F15).
fn new_mode(mode: u16) -> Mode {
    Mode::from_raw_mode(u32::from(mode) & 0o1777)
}

fn open(view: &View, path: &Path, how: How, mode: u16) -> Result<(PathBuf, File)> {
    let mut flags = match (how.read, how.write) {
        (true, true) => OFlags::RDWR,
        (true, false) => OFlags::RDONLY,
        (false, true) => OFlags::WRONLY,
        (false, false) => return Err(Errno::INVAL),
    };
    allow(how.write || !how.empty, Errno::INVAL)?;
    for _ in 0..OPENS {
        let found = find(view, path)?;
        if found.node.is_some() {
            allow(!(how.create && how.new), Errno::EXIST)?;
            let found = found.node()?;
            if how.write {
                found.to_write()?;
            }
            if how.empty {
                flags |= OFlags::TRUNC;
            }
            let file = found.reopen_file(flags)?;
            return Ok((found.path, file));
        }
        allow(how.create, Errno::NOENT)?;
        found.to_move(view)?;
        found.is_no_other_spelling(&view.tree)?;
        let new = OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        match rustix::fs::openat(&found.folder, &found.name, flags | new, new_mode(mode)) {
            Err(Errno::EXIST) => {}
            file => return Ok((found.path, file?.into())),
        }
    }
    Err(Errno::EXIST)
}

fn read(file: &File, offset: u64, length: usize) -> Result<Vec<u8>> {
    let mut content = vec![0; length.min(CONTENT)];
    let mut have = 0;
    while have < content.len() {
        match rustix::io::pread(
            file,
            &mut content[have..],
            offset.saturating_add(have as u64),
        ) {
            Ok(0) => break,
            Ok(count) => have += count,
            Err(Errno::INTR) => {}
            Err(error) => return Err(error),
        }
    }
    content.truncate(have);
    Ok(content)
}

fn write(file: &File, mut content: &[u8], mut offset: u64, append: bool) -> Result<()> {
    let flags = match append {
        true => ReadWriteFlags::APPEND,
        false => ReadWriteFlags::empty(),
    };
    if append {
        offset = 0;
    }
    // -1 would mean the present position of the file.
    allow(offset <= i64::MAX as u64, Errno::INVAL)?;
    while !content.is_empty() {
        let part = [IoSlice::new(content)];
        match rustix::io::pwritev2(file, &part, offset, flags) {
            Ok(0) => return Err(Errno::IO),
            Ok(count) => {
                content = &content[count..];
                offset = offset.saturating_add(count as u64);
            }
            Err(Errno::INTR) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn fetch(view: &View, path: &Path, most: usize) -> Result<Reply> {
    let file = existing(view, path)?.reopen_file(OFlags::RDONLY)?;
    let before = attributes(&file)?;
    let mut content = Vec::new();
    let mut is_whole = before.size <= most as u64;
    if is_whole {
        content = read(&file, 0, before.size as usize)?;
    }
    let after = attributes(&file)?;
    // Somebody writes it just now.
    is_whole &= content.len() as u64 == after.size;
    if !is_whole {
        content.clear();
    }
    Ok(Reply {
        answer: Answer::Fetched(after, is_whole.then_some(content.len() as u32)),
        order: 0,
        content,
    })
}

fn rename(view: &View, from: &Path, to: &Path, replace: Replace) -> Result<()> {
    let from = existing(view, from)?;
    from.to_move(view)?;
    let to = find(view, to)?;
    to.to_move(view)?;
    if to.node.is_none() {
        to.is_no_other_spelling(&view.tree)?;
    }
    let flags = match replace {
        Replace::Yes => RenameFlags::empty(),
        Replace::No => RenameFlags::NOREPLACE,
        Replace::Exchange => RenameFlags::EXCHANGE,
    };
    rustix::fs::renameat_with(&from.folder, &from.name, &to.folder, &to.name, flags)
}

fn change(
    file: impl AsFd,
    kind: FileKind,
    changes: Changes,
    set_size: impl FnOnce(u64) -> Result<()>,
) -> Result<()> {
    use FileKind::{File, Folder, Link};

    allow(matches!(kind, File | Folder | Link), Errno::ACCESS)?;
    if let Some(size) = changes.size {
        set_size(size)?;
    }
    if let Some(mode) = changes.mode {
        allow(kind != Link, Errno::OPNOTSUPP)?;
        let old = about(&file)?.stx_mode;
        // The bits that change the user stay when they are there, and never come
        // over the connection (F15).
        let mode = mode & 0o1777 | mode & old & 0o6000;
        let path = format!("/proc/self/fd/{}", file.as_fd().as_raw_fd());
        rustix::fs::chmod(path, Mode::from_raw_mode(mode.into()))?;
    }
    if changes.accessed.is_some() || changes.modified.is_some() {
        let time = |when| match when {
            None => (0, UTIME_OMIT),
            Some(When::Now) => (0, UTIME_NOW),
            Some(When::At(time)) => (time.seconds, time.nanoseconds.into()),
        };
        let time = |when| {
            let (tv_sec, tv_nsec) = time(when);
            Timespec { tv_sec, tv_nsec }
        };
        let times = Timestamps {
            last_access: time(changes.accessed),
            last_modification: time(changes.modified),
        };
        rustix::fs::utimensat(&file, "", &times, AtFlags::EMPTY_PATH)?;
    }
    Ok(())
}
