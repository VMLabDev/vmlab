//! The requests to one client, and what happens to them when the connection is
//! lost (D5, D6, W3 to W5).
//!
//! A request waits here until its answer is there. After a cut all that wait go
//! out again over the next channel, in their old order. The client knows by their
//! numbers which changes have run, so none runs twice. When the client stays away
//! for too long, everything that waits ends with an error and is never sent again.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::Duration;

use anyhow::{Context as _, Result as Outcome, bail};
use rustix::io::Errno;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, BufReader, split};
use tokio::sync::{Notify, Semaphore, oneshot, watch};
use tokio::time::{Instant, sleep_until};
use tracing::{info, warn};
use vmlab_link::conn::{Channel, Heard, read_message, send_message};

use crate::client_files::message::{Answer, Attributes, How, Mark, Request, Time};

pub(super) type Result<T> = std::result::Result<T, Errno>;

/// Requests that wait for their answers. More of them wait before this.
const PLACES: usize = 256;

/// The client keeps its answers from the oldest request on that has none yet, so
/// the newest one must not run away from it.
const SPAN: u64 = 1 << 15;

/// Until the client has said its own limit (W4).
const WAIT: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 20 });

/// Files that are opened again at a time, by a new client program.
const REOPENED: usize = 64;

/// Bytes that go into the channel in one step.
const BATCH: usize = 64 * 1024;

/// Which file it is, for a new client program (D5). The number of the device is
/// not in it, because it can be another one after a new start of the client.
pub(super) type Identity = (u64, Time);

pub(super) fn identity(of: &Attributes) -> Identity {
    (of.inode, of.created)
}

/// Who knows the files.
pub(super) trait Owner: Send + Sync {
    /// The present path of an open file. `None` when it has no name any more.
    fn path(&self, file: u64) -> Option<PathBuf>;

    /// The computer of the client was started again. What it had not written to
    /// its disk can be gone. It ran until `alive` at least.
    fn restarted(&self, alive: Instant);
}

/// An answer. A list is whole.
#[derive(Debug)]
pub(super) struct Reply {
    pub order: u64,
    pub answer: Answer,
    pub names: Vec<(OsString, Attributes)>,
    /// The labs with an allowed list, and its stamp.
    pub labs: Vec<(PathBuf, u64)>,
    pub content: Vec<u8>,
}

/// A file that is open at the client, until this value is dropped.
pub(super) struct RemoteFile {
    remote: Arc<Remote>,
    file: u64,
    read: bool,
    write: bool,
    identity: Identity,
    /// The number at the client, or 0 when the file is lost.
    number: AtomicU64,
}

impl RemoteFile {
    pub fn can_read(&self) -> bool {
        self.read
    }

    /// The end of its writes can have an error to say, so somebody can wait for
    /// this one and the drop does not.
    fn close(&self) {
        let number = self.number.swap(0, Ordering::SeqCst);
        if number != 0 {
            self.remote
                .push(Request::Close(number), Arc::default(), None, None);
        }
    }
}

impl Drop for RemoteFile {
    fn drop(&mut self) {
        self.close();
    }
}

struct Waiting {
    request: Request,
    content: Arc<[u8]>,
    file: Option<Arc<RemoteFile>>,
    /// The client may have it.
    is_sent: bool,
    names: Vec<(OsString, Attributes)>,
    labs: Vec<(PathBuf, u64)>,
    /// `None` when nobody waits, as for a close.
    reply: Option<oneshot::Sender<Result<Reply>>>,
}

impl Waiting {
    fn end(self, result: Result<Reply>) {
        if let Some(reply) = self.reply {
            let _ = reply.send(result);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    Up,
    /// The client is away, and requests wait for it.
    Away,
    /// It was away for too long.
    Failed,
    /// It never comes back (A6).
    Removed,
}

struct State {
    status: Status,
    session: Mark,
    next: u64,
    waiting: BTreeMap<u64, Waiting>,
    unsent: BTreeSet<u64>,
    /// Requests whose answers nobody wants any more, that may have opened a file.
    given_up: Vec<u64>,
    files: Vec<Weak<RemoteFile>>,
    /// Another one for each loss.
    loss: u64,
    boot: Option<(Mark, Heard)>,
    wait: Duration,
}

pub(super) struct Remote {
    state: Mutex<State>,
    /// Something is not sent yet.
    wake: Notify,
    /// The oldest request has its answer.
    room: Notify,
    places: Semaphore,
    failures: AtomicU64,
    pub turns: Turns,
    pub owner: OnceLock<Weak<dyn Owner>>,
}

/// Work on the newest channel of a kind. The one before ends first.
pub(super) struct Turns {
    newest: watch::Sender<u64>,
    turn: tokio::sync::Mutex<()>,
}

impl Turns {
    pub fn new() -> Self {
        Self {
            newest: watch::Sender::new(0),
            turn: tokio::sync::Mutex::new(()),
        }
    }

    /// Runs this until a newer one comes. `None` when that has happened.
    pub async fn run<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        let mut own = 0;
        self.newest.send_modify(|newest| {
            *newest += 1;
            own = *newest;
        });
        let mut newest = self.newest.subscribe();
        let is_old = newest.wait_for(|newest| *newest > own);
        tokio::select! {
            biased;
            _ = is_old => None,
            done = async {
                let _turn = self.turn.lock().await;
                work.await
            } => Some(done),
        }
    }
}

impl Remote {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State {
                status: Status::Away,
                session: rand::random(),
                next: 1,
                waiting: BTreeMap::new(),
                unsent: BTreeSet::new(),
                given_up: Vec::new(),
                files: Vec::new(),
                loss: 0,
                boot: None,
                wait: WAIT,
            }),
            wake: Notify::new(),
            room: Notify::new(),
            places: Semaphore::new(PLACES),
            failures: AtomicU64::new(0),
            turns: Turns::new(),
            owner: OnceLock::new(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Goes up each time that all waiting requests end with an error. A request
    /// that belongs to one of them must not be sent after that (W5).
    pub fn failures(&self) -> u64 {
        self.failures.load(Ordering::SeqCst)
    }

    /// The answer of the client. An error of the client is one here too.
    pub async fn ask(&self, request: Request) -> Result<Reply> {
        self.ask_with(request, Arc::default(), None).await
    }

    /// The same about an open file.
    pub async fn ask_file(&self, request: Request, file: &Arc<RemoteFile>) -> Result<Reply> {
        self.ask_with(request, Arc::default(), Some(file.clone()))
            .await
    }

    pub async fn ask_with(
        &self,
        request: Request,
        content: Arc<[u8]>,
        file: Option<Arc<RemoteFile>>,
    ) -> Result<Reply> {
        let reply = self.ask_raw(request, content, file).await?;
        match reply.answer {
            Answer::Error(error) => Err(of_client(error)),
            _ => Ok(reply),
        }
    }

    /// The same, but an error of the client is an answer, which has an order.
    pub async fn ask_raw(
        &self,
        request: Request,
        content: Arc<[u8]>,
        file: Option<Arc<RemoteFile>>,
    ) -> Result<Reply> {
        let _place = self.places.acquire().await.map_err(|_| Errno::IO)?;
        loop {
            let mut room = std::pin::pin!(self.room.notified());
            room.as_mut().enable();
            let is_near = {
                let state = self.lock();
                let oldest = state.waiting.keys().next();
                oldest.is_none_or(|oldest| state.next - oldest < SPAN)
            };
            if is_near {
                break;
            }
            room.await;
        }
        let (send, receive) = oneshot::channel();
        self.push(request, content, file, Some(send));
        receive.await.unwrap_or(Err(Errno::IO))
    }

    fn push(
        &self,
        request: Request,
        content: Arc<[u8]>,
        file: Option<Arc<RemoteFile>>,
        reply: Option<oneshot::Sender<Result<Reply>>>,
    ) {
        let waiting = Waiting {
            request,
            content,
            file,
            is_sent: false,
            names: Vec::new(),
            labs: Vec::new(),
            reply,
        };
        let mut state = self.lock();
        let is_refused = match state.status {
            Status::Up | Status::Away => false,
            // Else the file would stay open at the client.
            Status::Failed => waiting.reply.is_some(),
            Status::Removed => true,
        };
        if is_refused {
            // Dropped without the lock: it can hold the last use of a file.
            drop(state);
            return waiting.end(Err(Errno::IO));
        }
        let number = state.next;
        state.next += 1;
        state.waiting.insert(number, waiting);
        state.unsent.insert(number);
        drop(state);
        self.wake.notify_one();
    }

    /// Opens a file at the client.
    pub async fn open(
        self: &Arc<Self>,
        path: PathBuf,
        how: How,
        mode: u16,
    ) -> Result<(Arc<RemoteFile>, Attributes, u64)> {
        let reply = self.ask(Request::Open { path, how, mode }).await?;
        let Answer::Opened(number, attributes) = reply.answer else {
            return Err(Errno::IO);
        };
        let opened = Arc::new(RemoteFile {
            remote: self.clone(),
            file: super::tree::number(&attributes),
            read: how.read,
            write: how.write,
            identity: identity(&attributes),
            number: AtomicU64::new(number),
        });
        let mut state = self.lock();
        if state.files.len() == state.files.capacity() {
            state.files.retain(|file| file.strong_count() > 0);
        }
        state.files.push(Arc::downgrade(&opened));
        drop(state);
        Ok((opened, attributes, reply.order))
    }

    // ---- The channel -----------------------------------------------------

    /// Sends the requests over this channel until it ends or a newer one comes.
    pub async fn serve(self: &Arc<Self>, channel: Channel) {
        let heard = channel.heard();
        let work = async {
            // Also when a newer channel ends this.
            let _lost = scopeguard(|| self.lost(heard.last()));
            {
                // It is back, so requests wait again until the session has begun.
                let mut state = self.lock();
                if state.status == Status::Failed {
                    state.status = Status::Away;
                }
            }
            self.drive(channel).await
        };
        if let Some(Err(error)) = self.turns.run(work).await {
            info!("the channel for files has ended: {error:#}");
        }
    }

    async fn drive(self: &Arc<Self>, channel: Channel) -> Outcome<()> {
        let heard = channel.heard();
        let (from, mut to) = split(channel);
        let mut from = BufReader::with_capacity(BATCH, from);
        let (begin, given_up) = {
            let mut state = self.lock();
            let number = state.next;
            state.next += 1;
            let begin = Request::Begin {
                session: state.session,
                given_up: state.given_up.clone(),
            };
            (begin.encode(number, number), state.given_up.len())
        };
        send_message(&mut to, &begin).await?;
        let (_, reply) = receive(&mut from).await?.context("no answer")?;
        let Answer::Begun {
            is_known,
            boot,
            wait,
        } = reply.answer
        else {
            bail!("the client did not begin the session");
        };
        let last = {
            let mut state = self.lock();
            state.given_up.drain(..given_up);
            state.wait = Duration::from_secs(wait.into());
            let last = state.boot.replace((boot, heard));
            last.filter(|(old, _)| *old != boot)
        };
        if let (Some((_, heard)), Some(owner)) = (last, self.owner()) {
            owner.restarted(heard.last());
        }
        if !is_known {
            // When this ends in the middle, the next channel starts it again
            // with a session that the client does not know either.
            let session = std::mem::replace(&mut self.lock().session, rand::random());
            self.renew(&mut from, &mut to).await?;
            self.lock().session = session;
        }
        {
            let mut state = self.lock();
            if state.status == Status::Removed {
                bail!("the client was removed");
            }
            state.status = Status::Up;
            state.unsent = state.waiting.keys().copied().collect();
            for waiting in state.waiting.values_mut() {
                waiting.names.clear();
                waiting.labs.clear();
            }
        }
        self.wake.notify_one();
        tokio::select! {
            done = self.send_all(&mut to) => done,
            done = self.receive_all(&mut from) => done,
        }
    }

    fn owner(&self) -> Option<Arc<dyn Owner>> {
        self.owner.get()?.upgrade()
    }

    /// For a client program that knows nothing of the one before: opens the files
    /// again, and ends the changes that may have run.
    async fn renew(
        self: &Arc<Self>,
        from: &mut (impl AsyncRead + Unpin),
        to: &mut (impl AsyncWrite + Unpin),
    ) -> Outcome<()> {
        let (ended, files) = {
            let mut state = self.lock();
            // Its files are closed already.
            let is_over = |waiting: &Waiting| {
                matches!(waiting.request, Request::Close(_))
                    || waiting.is_sent && !waiting.request.can_run_twice()
            };
            let ended: Vec<_> = state
                .waiting
                .extract_if(.., |_, waiting| is_over(waiting))
                .collect();
            state.given_up.clear();
            let files: Vec<_> = state.files.iter().filter_map(Weak::upgrade).collect();
            for file in &files {
                file.number.store(0, Ordering::SeqCst);
            }
            (ended, files)
        };
        self.room.notify_waiters();
        for (_, waiting) in ended {
            waiting.end(Err(Errno::IO));
        }
        for files in files.chunks(REOPENED) {
            let mut asked = BTreeMap::new();
            for file in files {
                let Some(path) = self.owner().and_then(|owner| owner.path(file.file)) else {
                    continue;
                };
                let number = {
                    let mut state = self.lock();
                    state.next += 1;
                    state.next - 1
                };
                let open = Request::Open {
                    path,
                    how: How {
                        read: file.read,
                        write: file.write,
                        ..How::default()
                    },
                    mode: 0,
                };
                send_message(to, &open.encode(number, number)).await?;
                asked.insert(number, file);
            }
            while !asked.is_empty() {
                let (number, reply) = receive(from).await?.context("no answer")?;
                let file = asked.remove(&number).context("an unknown answer")?;
                match reply.answer {
                    Answer::Opened(number, attributes)
                        if identity(&attributes) == file.identity =>
                    {
                        file.number.store(number, Ordering::SeqCst);
                    }
                    Answer::Opened(number, _) => {
                        self.push(Request::Close(number), Arc::default(), None, None);
                    }
                    Answer::Error(_) => {}
                    _ => bail!("the client gave another answer"),
                }
            }
        }
        let lost = files.iter();
        let lost = lost.filter(|file| file.number.load(Ordering::SeqCst) == 0);
        match lost.count() {
            0 => {}
            count => warn!("{count} open files are not at the client any more"),
        }
        Ok(())
    }

    async fn send_all(&self, to: &mut (impl AsyncWrite + Unpin)) -> Outcome<()> {
        let mut batch = Vec::new();
        loop {
            batch.clear();
            let mut lost = Vec::new();
            {
                let mut state = self.lock();
                let oldest = state.waiting.keys().next().copied();
                while batch.len() < BATCH
                    && let Some(number) = state.unsent.pop_first()
                {
                    let Some(waiting) = state.waiting.get_mut(&number) else {
                        continue;
                    };
                    if let Some(file) = &waiting.file {
                        match file.number.load(Ordering::SeqCst) {
                            0 => {
                                lost.extend(state.waiting.remove(&number));
                                continue;
                            }
                            present => waiting.request.set_handle(present),
                        }
                    }
                    waiting.is_sent = true;
                    let oldest = oldest.unwrap_or(number);
                    let message = waiting.request.encode(number, oldest);
                    batch.extend((message.len() as u32).to_le_bytes());
                    batch.extend(message);
                    batch.extend(&waiting.content[..]);
                }
            }
            if !lost.is_empty() {
                self.room.notify_waiters();
            }
            for waiting in lost {
                waiting.end(Err(Errno::STALE));
            }
            if batch.is_empty() {
                self.wake.notified().await;
            } else {
                to.write_all(&batch).await?;
            }
        }
    }

    async fn receive_all(&self, from: &mut (impl AsyncRead + Unpin)) -> Outcome<()> {
        while let Some((number, mut reply)) = receive(from).await? {
            let ended = {
                let mut state = self.lock();
                // Given up in the meantime.
                let Some(waiting) = state.waiting.get_mut(&number) else {
                    continue;
                };
                match &mut reply.answer {
                    Answer::Names(names) => {
                        waiting.names.append(names);
                        continue;
                    }
                    // Its paths are only for a look at them by a person.
                    Answer::Allowed { lab, stamp, .. } => {
                        let lab = (std::mem::take(lab), *stamp);
                        // A long list comes in parts.
                        if waiting.labs.last() != Some(&lab) {
                            waiting.labs.push(lab);
                        }
                        continue;
                    }
                    _ => {}
                }
                reply.names = std::mem::take(&mut waiting.names);
                reply.labs = std::mem::take(&mut waiting.labs);
                state.waiting.remove(&number)
            };
            self.room.notify_waiters();
            let Some(mut waiting) = ended else { continue };
            let result = match waiting.reply.take() {
                Some(sender) => sender.send(Ok(reply)),
                None => Ok(()),
            };
            // Who wanted the file was killed.
            if let Err(Ok(Reply {
                answer: Answer::Opened(number, _),
                ..
            })) = result
            {
                self.push(Request::Close(number), Arc::default(), None, None);
            }
        }
        Ok(())
    }

    // ---- The loss --------------------------------------------------------

    /// The channel has ended, or there was none yet. The client has a limited time to
    /// come back, from its last sign of life on (W4).
    pub fn lost(self: &Arc<Self>, heard: Instant) {
        let (loss, end) = {
            let mut state = self.lock();
            if state.status == Status::Removed {
                return;
            }
            // One that has failed already does not wait a second time.
            if state.status == Status::Up {
                state.status = Status::Away;
            }
            state.loss += 1;
            (state.loss, heard + state.wait)
        };
        let remote = self.clone();
        tokio::spawn(async move {
            sleep_until(end).await;
            remote.fail(Some(loss));
        });
    }

    /// The client was removed, and never comes back.
    pub fn remove(&self) {
        self.fail(None);
    }

    /// A timeout applies only to the loss that started it. Removal is unconditional.
    fn fail(&self, loss: Option<u64>) {
        let ended = {
            let mut state = self.lock();
            state.status = match loss {
                Some(number) if state.loss == number && state.status == Status::Away => {
                    Status::Failed
                }
                Some(_) => return,
                None => Status::Removed,
            };
            self.failures.fetch_add(1, Ordering::SeqCst);
            let is_removed = state.status == Status::Removed;
            let ended: Vec<_> = state
                .waiting
                .extract_if(.., |_, waiting| is_removed || waiting.reply.is_some())
                .collect();
            for (number, waiting) in &ended {
                if waiting.is_sent && matches!(waiting.request, Request::Open { .. }) {
                    state.given_up.push(*number);
                }
            }
            ended
        };
        if loss.is_some() {
            warn!("the client is away for too long, so its files give errors now");
        }
        self.room.notify_waiters();
        for (_, waiting) in ended {
            waiting.end(Err(Errno::IO));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn reconnect_at_the_loss_warning_stays_up() {
    let remote = Remote::new();
    // Complete the session handshake as soon as the timeout is reported.
    let client = remote.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::WARN)
        .with_writer(move || {
            client.lock().status = Status::Up;
            std::io::sink()
        })
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    remote.lost(Instant::now());
    tokio::time::sleep(WAIT + Duration::from_secs(1)).await;
    assert_eq!(remote.lock().status, Status::Up);
}

/// Runs this when it is dropped.
fn scopeguard(end: impl FnMut()) -> impl Drop {
    struct Guard<F: FnMut()>(F);
    impl<F: FnMut()> Drop for Guard<F> {
        fn drop(&mut self) {
            (self.0)();
        }
    }
    Guard(end)
}

/// The client is another machine, so its number of an error can be anything.
pub(super) fn of_client(error: u16) -> Errno {
    match Errno::from_raw_os_error(error.into()) {
        // The kernel would never ask for such a thing again.
        Errno::NOSYS => Errno::IO,
        known if (1..512).contains(&error) => known,
        _ => Errno::IO,
    }
}

async fn receive(from: &mut (impl AsyncRead + Unpin)) -> Outcome<Option<(u64, Reply)>> {
    let Some(message) = read_message(from).await? else {
        return Ok(None);
    };
    let decoded = Answer::decode(&message).context("the client sent a broken answer")?;
    let (number, order, answer) = decoded;
    let mut content = vec![0; answer.content()];
    from.read_exact(&mut content).await?;
    let reply = Reply {
        order,
        answer,
        names: Vec::new(),
        labs: Vec::new(),
        content,
    };
    Ok(Some((number, reply)))
}
