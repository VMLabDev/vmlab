//! The guest half of the `fileops` RPC session (PRD §19.5).
//!
//! One channel, many requests in flight. The reader thread does nothing but
//! frame records off the channel and hand them to a small pool of workers, so
//! a slow request — a digest over a gigabyte, a read off a cold disk — never
//! stands in front of the ones behind it. Replies carry the request's own id
//! and go out in whatever order they finish, which is what the pipelining is
//! for: against a round trip per request, serialising would cost two orders
//! of magnitude of throughput.
//!
//! **Handles are scoped to the channel and die with it.** They live in this
//! session's table; a host `close` (or a dropped connection) drops the table
//! and with it every open file and directory, so a guest cannot be left
//! holding handles for a host that has forgotten them.
//!
//! Identity rides the open, not the request (§19.2): a session is one
//! account's view of the filesystem for its whole life, and each worker
//! adopts that identity for the life of its thread — the same shape `tail`
//! uses, and for the same reason. Minting failures fail the *open*, loudly.
//!
//! An operation that fails answers [`Reply::Error`] and the session carries
//! on. Only a record the decoder cannot frame kills the channel: there is no
//! resynchronisation point inside one.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};
use vmlab_agent_proto::fileops::{
    Attrs, DirEntry, ErrorCode, LinkKind, MAX_DATA, Op, OpenFlags, READDIR_CHUNK, RecordDecoder,
    Reply, Request, Response, SetAttrs, encode_record,
};
use vmlab_agent_proto::watch::EntryKind;
use vmlab_agent_proto::{AgentMsg, FrameKind, RecvWindow};

use crate::mux::{Credit, Input, Last, Mux, PathResolver};
use crate::spawn::{Adopter, Identity, Spawner};

/// How many requests are served at once. Enough that a slow operation does
/// not stall the ones queued behind it; small enough that a host pipelining
/// hard does not turn into an unbounded thread count.
const WORKERS: usize = 4;

/// One request waiting for a worker, with a write's bytes where it has them.
type Work = (Request, Vec<u8>);

/// The workers' shared end of the queue: `Receiver` is not clonable, so the
/// pool takes turns on one.
type WorkQueue = Arc<Mutex<Receiver<Work>>>;

/// How many decoded requests may queue for the workers. The bound is the
/// back-pressure: the reader grants receive window only once a request is
/// enqueued, so a host that pipelines past what the guest can serve is
/// throttled by the credit window rather than by an unbounded queue.
const WORK_QUEUE: usize = 64;

/// The most handles one session holds open at once (code review F61d).
/// A transfer holds a handful; a tree push pipelines at most
/// [`WORK_QUEUE`] requests, so this is far past any honest client.
pub(crate) const MAX_HANDLES: usize = 1024;

/// Open a file session on channel `id`, serving `identity`'s view of the
/// filesystem. `resolve` maps host-supplied guest paths (a container
/// micro-VM resolves them inside its rootfs).
pub fn open(mux: &Mux, spawner: &dyn Spawner, identity: &Identity, id: u32, resolve: PathResolver) {
    let mux = &mux.for_channel(id);
    // Minting can fail — a missing account, a wrong secret — and §19.2 says
    // that is loud rather than a silent fall back to the agent identity.
    let adopter = match spawner.adopter(identity) {
        Ok(a) => a,
        Err(e) => {
            mux.send_error(Some(id), format!("fileops: {e}"));
            return;
        }
    };
    let Some((input, credit)) = mux.register(id, None, None) else {
        return;
    };
    let session = Arc::new(Session {
        mux: mux.clone(),
        id,
        credit,
        wire: Mutex::new(()),
        handles: Mutex::new(HashMap::new()),
        next_handle: AtomicU64::new(1),
        resolve,
    });
    mux.send_ctrl(&AgentMsg::Opened { id });

    let (tx, rx) = sync_channel::<Work>(WORK_QUEUE);
    let rx = Arc::new(Mutex::new(rx));
    let adopter = Arc::new(adopter);
    for _ in 0..WORKERS {
        let session = session.clone();
        let rx = rx.clone();
        let adopter = adopter.clone();
        thread::spawn(move || worker(session, rx, adopter));
    }
    thread::spawn(move || read_loop(session, input, tx));
}

/// Frame records off the channel and hand them to the workers. The one thing
/// this thread must not do is serve a request: a read that blocks here would
/// stop the channel being read at all, and with it every reply's credit.
fn read_loop(session: Arc<Session>, input: crate::mux::InputRx, tx: SyncSender<Work>) {
    let mut decoder = RecordDecoder::new();
    let mut window = RecvWindow::default();
    for msg in input {
        let Input::Bytes(bytes) = msg else { continue };
        let consumed = bytes.len();
        decoder.push(&bytes);
        loop {
            match decoder.next_record::<Request>() {
                Ok(Some(work)) => {
                    if tx.send(work).is_err() {
                        return; // workers gone: the session is over
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    session.mux.send_error(Some(session.id), e);
                    session.mux.remove_finished(session.id);
                    return;
                }
            }
        }
        // Granted only now: a full work queue is what throttles a host that
        // pipelines past what this guest can serve.
        if let Some(grant) = window.recv(consumed) {
            session.mux.send_ctrl(&AgentMsg::WindowAdjust {
                id: session.id,
                bytes: grant,
            });
        }
    }
    // The host closed the channel (or the mux tore it down): drop every
    // handle this session held.
    session.handles.lock().expect("handles lock").clear();
}

/// Serve requests until the queue closes, as the session's identity.
fn worker(session: Arc<Session>, rx: WorkQueue, adopter: Arc<Adopter>) {
    // Adopted for the thread's life rather than per request: every open this
    // thread makes is then that account's (see [`crate::spawn::Adopted`]).
    let _adopted = match adopter() {
        Ok(a) => a,
        Err(e) => {
            session
                .mux
                .send_error(Some(session.id), format!("fileops: {e}"));
            session.mux.remove_finished(session.id);
            return;
        }
    };
    loop {
        let work = { rx.lock().expect("work queue lock").recv() };
        let Ok((request, payload)) = work else { return };
        let (reply, bytes) = session.serve(request.op, payload);
        session.reply(request.id, reply, &bytes);
    }
}

/// One live file session: its handle table and its half of the wire.
struct Session {
    mux: Mux,
    id: u32,
    credit: Arc<Credit>,
    /// Held for the length of one record, so two workers replying at once
    /// cannot interleave their bytes inside the channel's byte stream.
    wire: Mutex<()>,
    handles: Mutex<HashMap<u64, Arc<Handle>>>,
    next_handle: AtomicU64,
    resolve: PathResolver,
}

/// What a handle refers to. A file is addressed by offset on every read and
/// write, so workers share it without a lock; a directory is a cursor, so it
/// takes one.
enum Handle {
    File {
        file: File,
        append: bool,
    },
    /// Boxed: a `ReadDir` is hundreds of bytes on Windows and every file
    /// handle would otherwise carry that weight.
    Dir(Box<Mutex<DirCursor>>),
}

struct DirCursor<I = std::fs::ReadDir> {
    path: String,
    iter: I,
    error: Option<OpError>,
}

impl<I: Iterator<Item = std::io::Result<std::fs::DirEntry>>> DirCursor<I> {
    fn read(&mut self) -> Result<Reply, OpError> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        // The iterator may have advanced past an unreadable entry. A retry
        // must never turn a partial listing into a successful one.
        self.read_chunk()
            .inspect_err(|e| self.error = Some(e.clone()))
    }

    fn read_chunk(&mut self) -> Result<Reply, OpError> {
        let mut entries = Vec::new();
        while entries.len() < READDIR_CHUNK {
            let Some(entry) = self.iter.next() else {
                return Ok(Reply::Entries { entries, eof: true });
            };
            let entry = entry.context(&self.path)?;
            let name = entry.file_name().into_string().map_err(|_| OpError {
                code: ErrorCode::Failure,
                msg: format!("directory entry {:?} is not UTF-8", entry.path()),
            })?;
            let meta = entry.metadata().map_err(|e| OpError {
                code: ErrorCode::of(&e),
                msg: format!("{}: {e}", entry.path().display()),
            })?;
            entries.push(DirEntry {
                name,
                attrs: attrs_of(&meta),
            });
        }
        Ok(Reply::Entries {
            entries,
            eof: false,
        })
    }
}

impl Session {
    /// Write one reply to the channel, chunked into the credit window. The
    /// record is atomic on the wire; a closed channel drops it.
    fn reply(&self, id: u64, reply: Reply, payload: &[u8]) {
        let bytes = encode_record(&Response { id, reply }, payload);
        let _wire = self.wire.lock().expect("wire lock");
        let mut off = 0;
        while off < bytes.len() {
            let take = self.credit.take(bytes.len() - off);
            if take == 0 {
                return; // channel closed under us
            }
            self.mux
                .send_data(FrameKind::Data, self.id, &bytes[off..off + take]);
            off += take;
        }
    }

    /// The request's path as this session reaches it; `last` says whether
    /// the operation goes through a symlink it names or acts on the link.
    fn path(&self, path: &str, last: Last) -> Result<String, OpError> {
        (self.resolve)(path.to_string(), last).context(path)
    }

    fn take_handle(&self, handle: u64) -> Option<Arc<Handle>> {
        self.handles.lock().expect("handles lock").remove(&handle)
    }

    fn get_handle(&self, handle: u64) -> Option<Arc<Handle>> {
        self.handles
            .lock()
            .expect("handles lock")
            .get(&handle)
            .cloned()
    }

    /// Refuse an open before it touches the guest when the table is full.
    fn room_for_handle(&self) -> Result<(), OpError> {
        if self.handles.lock().expect("handles lock").len() >= MAX_HANDLES {
            return Err(too_many_handles());
        }
        Ok(())
    }

    /// Hand out a handle, never past [`MAX_HANDLES`] (code review F61d): a
    /// host that opens and never closes would otherwise hold guest file
    /// descriptors until the agent itself runs out. Checked again here
    /// because two workers can pass [`Self::room_for_handle`] at once; the
    /// refused handle is dropped, which closes it.
    fn insert_handle(&self, handle: Handle) -> Result<u64, OpError> {
        let mut handles = self.handles.lock().expect("handles lock");
        if handles.len() >= MAX_HANDLES {
            return Err(too_many_handles());
        }
        let id = self.next_handle.fetch_add(1, Ordering::SeqCst);
        handles.insert(id, Arc::new(handle));
        Ok(id)
    }

    /// Serve one operation. The payload is a write's bytes; the returned
    /// bytes are a read's.
    fn serve(&self, op: Op, payload: Vec<u8>) -> (Reply, Vec<u8>) {
        match self.try_serve(op, payload) {
            Ok(answer) => answer,
            Err(e) => (
                Reply::Error {
                    code: e.code,
                    msg: e.msg,
                },
                Vec::new(),
            ),
        }
    }

    fn try_serve(&self, op: Op, payload: Vec<u8>) -> Result<(Reply, Vec<u8>), OpError> {
        let ok = |reply| Ok((reply, Vec::new()));
        match op {
            Op::Open { path, flags, mode } => {
                self.room_for_handle()?;
                let path = self.path(&path, Last::Follow)?;
                let file = open_file(&path, flags, mode).context(&path)?;
                ok(Reply::Handle {
                    handle: self.insert_handle(Handle::File {
                        file,
                        append: flags.append,
                    })?,
                })
            }
            Op::Close { handle } => {
                self.take_handle(handle).ok_or_else(bad_handle)?;
                ok(Reply::Ok)
            }
            Op::Read {
                handle,
                offset,
                len,
            } => {
                let entry = self.get_handle(handle).ok_or_else(bad_handle)?;
                let Handle::File { file, .. } = entry.as_ref() else {
                    return Err(bad_handle());
                };
                // Refused rather than quietly clamped: a short answer means
                // end-of-file, so silently returning less than was asked for
                // would read as a truncated file.
                if len as usize > MAX_DATA {
                    return Err(OpError {
                        code: ErrorCode::Failure,
                        msg: format!("read of {len} bytes exceeds the {MAX_DATA}-byte record cap"),
                    });
                }
                let mut buf = vec![0u8; len as usize];
                let n = read_at(file, offset, &mut buf)?;
                buf.truncate(n);
                Ok((Reply::Data, buf))
            }
            Op::Write { handle, offset } => {
                let entry = self.get_handle(handle).ok_or_else(bad_handle)?;
                let Handle::File { file, append } = entry.as_ref() else {
                    return Err(bad_handle());
                };
                write_at(file, offset, &payload, *append)?;
                ok(Reply::Ok)
            }
            Op::Fstat { handle } => {
                let entry = self.get_handle(handle).ok_or_else(bad_handle)?;
                let Handle::File { file, .. } = entry.as_ref() else {
                    return Err(bad_handle());
                };
                ok(Reply::Attrs {
                    attrs: attrs_of(&file.metadata()?),
                })
            }
            Op::Fsetstat { handle, attrs } => {
                let entry = self.get_handle(handle).ok_or_else(bad_handle)?;
                let Handle::File { file, .. } = entry.as_ref() else {
                    return Err(bad_handle());
                };
                if let Some(size) = attrs.size {
                    file.set_len(size)?;
                }
                apply_attrs_to_file(file, &attrs)?;
                ok(Reply::Ok)
            }
            Op::Stat { path } => {
                let path = self.path(&path, Last::Follow)?;
                ok(Reply::Attrs {
                    attrs: attrs_of(&std::fs::metadata(&path).context(&path)?),
                })
            }
            Op::Lstat { path } => {
                let path = self.path(&path, Last::Keep)?;
                ok(Reply::Attrs {
                    attrs: attrs_of(&std::fs::symlink_metadata(&path).context(&path)?),
                })
            }
            // Only resizing needs data write access. Apply any timestamps
            // after resizing, on the same handle, since resizing changes mtime.
            Op::Setstat { path, attrs } => {
                let path = self.path(&path, Last::Follow)?;
                if let Some(mode) = attrs.mode {
                    set_mode(&path, mode).context(&path)?;
                }
                let times = attrs.mtime_ns.is_some() || attrs.atime_ns.is_some();
                if let Some(size) = attrs.size {
                    let file = open_bounded(OpenOptions::new().write(true), &path, Last::Follow)
                        .context(&path)?;
                    file.set_len(size).context(&path)?;
                    if times {
                        set_times(&file, &attrs).context(&path)?;
                    }
                } else if times {
                    set_path_times(&path, &attrs).context(&path)?;
                }
                ok(Reply::Ok)
            }
            Op::OpenDir { path } => {
                self.room_for_handle()?;
                let path = self.path(&path, Last::Follow)?;
                let iter = std::fs::read_dir(&path).context(&path)?;
                ok(Reply::Handle {
                    handle: self.insert_handle(Handle::Dir(Box::new(Mutex::new(DirCursor {
                        path,
                        iter,
                        error: None,
                    }))))?,
                })
            }
            Op::ReadDir { handle } => {
                let entry = self.get_handle(handle).ok_or_else(bad_handle)?;
                let Handle::Dir(cursor) = entry.as_ref() else {
                    return Err(bad_handle());
                };
                let mut cursor = cursor.lock().expect("dir cursor lock");
                ok(cursor.read()?)
            }
            Op::Mkdir {
                path,
                mode,
                case_sensitive,
            } => {
                let path = self.path(&path, Last::Keep)?;
                std::fs::create_dir(&path).context(&path)?;
                if let Some(mode) = mode {
                    set_mode(&path, mode)?;
                }
                // While the directory is still empty — the only window NTFS
                // accepts the flag in, which is why it rides the creation.
                if case_sensitive {
                    set_case_sensitive(&path).context(&path)?;
                }
                ok(Reply::Ok)
            }
            Op::Rmdir { path } => {
                let path = self.path(&path, Last::Keep)?;
                std::fs::remove_dir(&path).context(&path)?;
                ok(Reply::Ok)
            }
            Op::Remove { path } => {
                let path = self.path(&path, Last::Keep)?;
                std::fs::remove_file(&path).context(&path)?;
                ok(Reply::Ok)
            }
            Op::Rename { from, to } => {
                // A rename moves the link it names, not what the link names.
                let (from, to) = (self.path(&from, Last::Keep)?, self.path(&to, Last::Keep)?);
                std::fs::rename(&from, &to).context(&from)?;
                ok(Reply::Ok)
            }
            Op::Install { from, to, exchange } => {
                let (from, to) = (self.path(&from, Last::Keep)?, self.path(&to, Last::Keep)?);
                install(&from, &to, exchange).context(&from)?;
                ok(Reply::Ok)
            }
            Op::Realpath { path } => {
                let resolved = self.path(&path, Last::Follow)?;
                // Where the session's paths are resolved inside a root (a
                // container), the answer is a path of that root: the client
                // sends it back in a later request, and the root goes in
                // front of it again there (guest-agent review F13).
                let root = self.path("/", Last::Keep)?;
                ok(Reply::Name {
                    path: match seen_from(&root, &resolved) {
                        Some(seen) => seen,
                        None => realpath(&resolved),
                    },
                })
            }
            Op::Symlink { target, link, kind } => {
                let link = self.path(&link, Last::Keep)?;
                symlink(&target, &link, kind).context(&link)?;
                ok(Reply::Ok)
            }
            Op::Readlink { path } => {
                let path = self.path(&path, Last::Keep)?;
                let target = std::fs::read_link(&path)
                    .context(&path)?
                    .into_os_string()
                    .into_string()
                    .map_err(|_| OpError {
                        code: ErrorCode::Failure,
                        msg: format!("{path}: symlink target is not UTF-8"),
                    })?;
                ok(Reply::Name { path: target })
            }
            // The guest's own digest of what is on its disk: the strongest
            // thing the whole-file transfer offered, kept when it retired.
            Op::Digest { path, no_follow } => {
                let last = if no_follow { Last::Keep } else { Last::Follow };
                let path = self.path(&path, last)?;
                let (sha256, len) = digest_file(&path, last).context(&path)?;
                ok(Reply::Digest { sha256, len })
            }
        }
    }
}

/// A failed operation, in the vocabulary the reply carries.
#[derive(Clone)]
struct OpError {
    code: ErrorCode,
    msg: String,
}

impl From<std::io::Error> for OpError {
    fn from(e: std::io::Error) -> OpError {
        OpError {
            code: ErrorCode::of(&e),
            msg: e.to_string(),
        }
    }
}

fn too_many_handles() -> OpError {
    OpError {
        code: ErrorCode::Failure,
        msg: format!("this channel already holds {MAX_HANDLES} open handles; close some first"),
    }
}

fn bad_handle() -> OpError {
    OpError {
        code: ErrorCode::BadHandle,
        msg: "no such handle on this channel".into(),
    }
}

/// Name the path in the failure. A client pipelining 64 requests cannot tell
/// from the id alone which file "permission denied" was about.
trait Context<T> {
    fn context(self, path: &str) -> Result<T, OpError>;
}

impl<T> Context<T> for std::io::Result<T> {
    fn context(self, path: &str) -> Result<T, OpError> {
        self.map_err(|e| OpError {
            code: ErrorCode::of(&e),
            msg: format!("{path}: {e}"),
        })
    }
}

/// Open `path`, refusing what would take a worker for good (guest-agent
/// review F8): a FIFO blocks in `open(2)` until a peer comes, a character
/// device such as `/dev/zero` has no end for a digest to reach, and a worker
/// has no cancel. The path is checked first, so the refusal reads the same
/// for every access; `O_NONBLOCK` then makes the open itself return if a
/// FIFO was put there in between, and the handle is checked again. A block
/// device is finite and stays allowed. Windows has no such check.
fn open_bounded(opts: &mut OpenOptions, path: &str, last: Last) -> std::io::Result<File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let (meta, flags) = match last {
            Last::Follow => (std::fs::metadata(path), 0),
            Last::Keep => (std::fs::symlink_metadata(path), libc::O_NOFOLLOW),
        };
        if let Ok(meta) = meta {
            refuse_endless(&meta)?;
        }
        opts.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY | flags);
    }
    #[cfg(windows)]
    if last == Last::Keep {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = opts.open(path)?;
    #[cfg(windows)]
    if last == Last::Keep {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(std::io::Error::other("cannot digest a reparse point"));
        }
    }
    #[cfg(unix)]
    refuse_endless(&file.metadata()?)?;
    Ok(file)
}

#[cfg(unix)]
fn refuse_endless(meta: &std::fs::Metadata) -> std::io::Result<()> {
    use std::os::unix::fs::FileTypeExt;
    let kind = meta.file_type();
    if kind.is_fifo() || kind.is_char_device() || kind.is_socket() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    Ok(())
}

fn open_file(path: &str, flags: OpenFlags, mode: Option<u32>) -> std::io::Result<File> {
    let mut opts = OpenOptions::new();
    // An open that names no access at all is a read, which is what a client
    // that sent no flags meant.
    opts.read(flags.read || !(flags.write || flags.append));
    opts.write(flags.write);
    opts.append(flags.append);
    opts.truncate(flags.truncate);
    opts.create(flags.create && !flags.exclusive);
    opts.create_new(flags.exclusive);
    #[cfg(unix)]
    if let Some(mode) = mode {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(mode);
    }
    let file = open_bounded(&mut opts, path, Last::Follow)?;
    // `OpenOptionsExt::mode` only takes when the open actually created the
    // file, and a push over one that already exists still means the mode it
    // asked for. Windows has no Unix bits and ignores this entirely — the
    // rule the retired whole-file `mode` carried, kept verbatim.
    if let Some(mode) = mode
        && (flags.create || flags.exclusive)
    {
        set_mode_of(&file, mode)?;
    }
    Ok(file)
}

/// `offset + done`, or an error where a client's offset would carry it past
/// `u64::MAX` (code review F61d) rather than wrap onto the file's start.
fn at(offset: u64, done: usize) -> std::io::Result<u64> {
    offset.checked_add(done as u64).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "offset past the largest file offset",
        )
    })
}

#[cfg(unix)]
fn read_at(file: &File, offset: u64, buf: &mut [u8]) -> std::io::Result<usize> {
    use std::os::unix::fs::FileExt;
    let mut done = 0;
    while done < buf.len() {
        match file.read_at(&mut buf[done..], at(offset, done)?)? {
            0 => break,
            n => done += n,
        }
    }
    Ok(done)
}

#[cfg(windows)]
fn read_at(file: &File, offset: u64, buf: &mut [u8]) -> std::io::Result<usize> {
    use std::os::windows::fs::FileExt;
    let mut done = 0;
    while done < buf.len() {
        match file.seek_read(&mut buf[done..], at(offset, done)?)? {
            0 => break,
            n => done += n,
        }
    }
    Ok(done)
}

fn write_at(file: &File, offset: u64, buf: &[u8], append: bool) -> std::io::Result<()> {
    if append {
        // `O_APPEND` means the offset is not the client's to choose.
        use std::io::Write;
        let mut sink: &File = file;
        return sink.write_all(buf);
    }
    let mut done = 0;
    while done < buf.len() {
        let n = write_some(file, at(offset, done)?, &buf[done..])?;
        if n == 0 {
            return Err(std::io::Error::from(std::io::ErrorKind::WriteZero));
        }
        done += n;
    }
    Ok(())
}

#[cfg(unix)]
fn write_some(file: &File, offset: u64, buf: &[u8]) -> std::io::Result<usize> {
    use std::os::unix::fs::FileExt;
    file.write_at(buf, offset)
}

#[cfg(windows)]
fn write_some(file: &File, offset: u64, buf: &[u8]) -> std::io::Result<usize> {
    use std::os::windows::fs::FileExt;
    file.seek_write(buf, offset)
}

fn attrs_of(meta: &std::fs::Metadata) -> Attrs {
    let kind = if meta.is_dir() {
        EntryKind::Dir
    } else if meta.is_symlink() {
        EntryKind::Symlink
    } else if meta.is_file() {
        EntryKind::File
    } else {
        EntryKind::Other
    };
    Attrs {
        kind,
        size: meta.len(),
        mtime_ns: meta.modified().map(nanos).unwrap_or(0),
        atime_ns: meta.accessed().map(nanos).unwrap_or(0),
        mode: mode_of(meta),
    }
}

fn nanos(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_nanos() as i64,
        Err(e) => -(e.duration().as_nanos() as i64),
    }
}

#[cfg(unix)]
fn mode_of(meta: &std::fs::Metadata) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    Some(meta.permissions().mode() & 0o7777)
}

#[cfg(not(unix))]
fn mode_of(_meta: &std::fs::Metadata) -> Option<u32> {
    None
}

/// Apply the settable attributes. `size` is the caller's to apply first (it
/// needs the file, not the path).
fn apply_attrs_to_file(file: &File, attrs: &SetAttrs) -> std::io::Result<()> {
    if let Some(mode) = attrs.mode {
        set_mode_of(file, mode)?;
    }
    if attrs.mtime_ns.is_some() || attrs.atime_ns.is_some() {
        set_times(file, attrs)?;
    }
    Ok(())
}

#[cfg(unix)]
fn set_mode_of(file: &File, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    file.set_permissions(std::fs::Permissions::from_mode(mode))
}

/// Unix permission bits, ignored on Windows — the rule the retired
/// whole-file `mode` carried, kept verbatim.
#[cfg(not(unix))]
fn set_mode_of(_file: &File, _mode: u32) -> std::io::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn set_mode(path: &str, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn set_mode(_path: &str, _mode: u32) -> std::io::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn set_path_times(path: &str, attrs: &SetAttrs) -> std::io::Result<()> {
    fn timestamp(ns: Option<i64>) -> libc::timespec {
        match ns {
            Some(ns) => libc::timespec {
                tv_sec: ns.div_euclid(1_000_000_000) as _,
                tv_nsec: ns.rem_euclid(1_000_000_000) as _,
            },
            None => libc::timespec {
                tv_sec: 0,
                tv_nsec: libc::UTIME_OMIT as _,
            },
        }
    }

    refuse_endless(&std::fs::metadata(path)?)?;
    let path = std::ffi::CString::new(path)?;
    let times = [timestamp(attrs.atime_ns), timestamp(attrs.mtime_ns)];
    // SAFETY: the terminated path and both timestamps live through the call.
    if unsafe { libc::utimensat(libc::AT_FDCWD, path.as_ptr(), times.as_ptr(), 0) } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(windows)]
fn set_path_times(path: &str, attrs: &SetAttrs) -> std::io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_WRITE_ATTRIBUTES,
    };

    let file = OpenOptions::new()
        .access_mode(FILE_WRITE_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    set_times(&file, attrs)
}

fn set_times(file: &File, attrs: &SetAttrs) -> std::io::Result<()> {
    let mut times = std::fs::FileTimes::new();
    if let Some(ns) = attrs.mtime_ns {
        times = times.set_modified(from_nanos(ns));
    }
    if let Some(ns) = attrs.atime_ns {
        times = times.set_accessed(from_nanos(ns));
    }
    file.set_times(times)
}

fn from_nanos(ns: i64) -> SystemTime {
    let d = std::time::Duration::from_nanos(ns.unsigned_abs());
    if ns < 0 {
        UNIX_EPOCH - d
    } else {
        UNIX_EPOCH + d
    }
}

/// Ask the filesystem for a case-sensitive directory.
///
/// On a Linux guest every directory already is one, so the request is
/// satisfied by construction. On Windows it is NTFS's per-directory flag,
/// which only takes while the directory is empty — the whole reason it rides
/// [`Op::Mkdir`] rather than a later `setstat`.
#[cfg(not(windows))]
fn set_case_sensitive(_path: &str) -> std::io::Result<()> {
    Ok(())
}

#[cfg(windows)]
fn set_case_sensitive(path: &str) -> std::io::Result<()> {
    let out = std::process::Command::new("fsutil.exe")
        .args(["file", "setCaseSensitiveInfo", path, "enable"])
        .output()?;
    if out.status.success() {
        return Ok(());
    }
    // A filesystem with no concept of the flag, or a Windows build without
    // WSL's optional component, refuses it — say so rather than reporting a
    // case-sensitive directory that is not one.
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        format!(
            "this guest cannot make a directory case-sensitive: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ),
    ))
}

#[cfg(unix)]
fn symlink(target: &str, link: &str, _kind: LinkKind) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

/// Windows picks a different object for a file link and a directory link and
/// cannot infer which from a target that is not there yet — so the kind rides
/// the request (§19.5).
#[cfg(windows)]
fn symlink(target: &str, link: &str, kind: LinkKind) -> std::io::Result<()> {
    match kind {
        LinkKind::File => std::os::windows::fs::symlink_file(target, link),
        LinkKind::Dir => std::os::windows::fs::symlink_dir(target, link),
    }
}

/// `resolved` as a client of a session rooted at `root` names it, or `None`
/// where the session has no root of its own (`/` resolves to itself) and the
/// path is the guest's as it stands.
///
/// The resolver has already followed every link inside the root and stopped
/// `..` at it, so the answer is `resolved` without the root in front. It is
/// not canonicalised: that would follow links in the root's own path, which
/// the client never named.
fn seen_from(root: &str, resolved: &str) -> Option<String> {
    let root = std::path::Path::new(root);
    // `/` has no parent: the session is not rooted anywhere of its own.
    root.parent()?;
    let inside = std::path::Path::new(resolved).strip_prefix(root).ok()?;
    Some(
        std::path::Path::new("/")
            .join(inside)
            .to_string_lossy()
            .into_owned(),
    )
}

/// Canonicalise where the path exists, and fall back to what the client can
/// still use where it does not — a client asks `realpath` about files it is
/// about to create, and an error there would break the transfer before it
/// began.
fn realpath(path: &str) -> String {
    if let Ok(real) = std::fs::canonicalize(path) {
        let real = real.to_string_lossy().into_owned();
        // Windows canonicalises to the `\\?\` verbatim form, which most tools
        // cannot take back.
        return real
            .strip_prefix(r"\\?\")
            .map(str::to_string)
            .unwrap_or(real);
    }
    let p = std::path::Path::new(path);
    if p.is_absolute() {
        return path.to_string();
    }
    match std::env::current_dir() {
        Ok(cwd) => cwd.join(p).to_string_lossy().into_owned(),
        Err(_) => path.to_string(),
    }
}

#[cfg(unix)]
fn install(from: &str, to: &str, exchange: bool) -> std::io::Result<()> {
    let from = std::ffi::CString::new(from)?;
    let to = std::ffi::CString::new(to)?;
    #[cfg(target_os = "linux")]
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            if exchange {
                libc::RENAME_EXCHANGE
            } else {
                libc::RENAME_NOREPLACE
            },
        )
    };
    #[cfg(target_os = "macos")]
    let result = unsafe {
        libc::renamex_np(
            from.as_ptr(),
            to.as_ptr(),
            if exchange {
                libc::RENAME_SWAP
            } else {
                libc::RENAME_EXCL
            },
        )
    };
    if result == -1 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(windows)]
fn install(from: &str, to: &str, exchange: bool) -> std::io::Result<()> {
    // Windows lacks an exchange rename. Park the old entry beside the
    // unique temp. Even recovery must never overwrite a concurrent save.
    fn move_new(from: &str, to: &str) -> std::io::Result<()> {
        use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<_>>();
        if unsafe { MoveFileExW(wide(from).as_ptr(), wide(to).as_ptr(), 0) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }
    if !exchange {
        return move_new(from, to);
    }
    let parked = format!("{from}.old");
    move_new(to, &parked)?;
    if let Err(e) = move_new(from, to) {
        move_new(&parked, to).map_err(|restore| {
            std::io::Error::other(format!("{e}, displaced entry at {parked}: {restore}"))
        })?;
        return Err(e);
    }
    move_new(&parked, from)
        .map_err(|e| std::io::Error::other(format!("displaced entry at {parked}: {e}")))
}

fn digest_file(path: &str, last: Last) -> std::io::Result<(String, u64)> {
    let mut file = open_bounded(OpenOptions::new().read(true), path, last)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut len = 0u64;
    loop {
        match file.read(&mut buf)? {
            0 => break,
            n => {
                hasher.update(&buf[..n]);
                len += n as u64;
            }
        }
    }
    Ok((hex(&hasher.finalize()), len))
}

pub fn hex(digest: &[u8]) -> String {
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_preserves_the_entry_present_at_commit() {
        let dir = tempfile::tempdir().unwrap();
        let temp = dir.path().join("temp");
        let dest = dir.path().join("dest");
        let (from, to) = (temp.to_str().unwrap(), dest.to_str().unwrap());
        std::fs::write(from, "incoming").unwrap();
        assert!(install(from, to, true).is_err());
        std::fs::write(to, "late edit").unwrap();
        assert!(install(from, to, false).is_err());
        assert_eq!(std::fs::read_to_string(to).unwrap(), "late edit");
        install(from, to, true).unwrap();
        assert_eq!(std::fs::read_to_string(from).unwrap(), "late edit");
        assert_eq!(std::fs::read_to_string(to).unwrap(), "incoming");
    }

    #[test]
    fn readdir_stops_on_iterator_error_and_remembers_it() {
        let mut cursor = DirCursor {
            path: "workspace".into(),
            iter: std::iter::once(Err(std::io::Error::other("listing failed")))
                .chain(std::iter::from_fn(|| panic!("retried a failed iterator"))),
            error: None,
        };
        for _ in 0..2 {
            let error = cursor.read().unwrap_err();
            assert_eq!(error.code, ErrorCode::Failure);
            assert_eq!(error.msg, "workspace: listing failed");
        }
    }

    #[cfg(unix)]
    #[test]
    fn readdir_reports_metadata_failure_after_enumeration() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vanished");
        File::create(&path).unwrap();
        let entry = std::fs::read_dir(dir.path()).unwrap().next().unwrap();
        std::fs::remove_file(&path).unwrap();
        let mut cursor = DirCursor {
            path: dir.path().display().to_string(),
            iter: std::iter::once(entry),
            error: None,
        };
        for _ in 0..2 {
            let error = cursor.read().unwrap_err();
            assert_eq!(error.code, ErrorCode::NoSuchFile);
            assert!(error.msg.contains("vanished"));
        }
    }
}
