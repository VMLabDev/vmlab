//! The mount itself. All that depends on `fuser` is in this file, because that
//! library changes its interface often.
//!
//! The threads of `fuser` only take the requests of the kernel. Each one becomes
//! a task, so no thread waits for the client.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use fuser::{
    AccessFlags, BsdFileFlags, Config, CopyFileRangeFlags, Errno, FallocateFlags, FileAttr,
    FileHandle, FileType, Filesystem, FopenFlags, Generation, INodeNo, InitFlags, IoctlFlags,
    KernelConfig, LockOwner, Mode, MountOption, Notifier, OpenAccMode, OpenFlags, Owner,
    RenameFlags, ReplyAttr, ReplyBmap, ReplyCopyFileRange, ReplyCreate, ReplyData, ReplyDirectory,
    ReplyDirectoryPlus, ReplyEmpty, ReplyEntry, ReplyIoctl, ReplyLseek, ReplyOpen, ReplyPoll,
    ReplyStatfs, ReplyStatx, ReplyWrite, ReplyXattr, Request, SecurityContext, Session, SetAttr,
    StatxMask, TimeOrNow, Whence, WriteFlags, XattrFlags,
};
use tokio::runtime::Handle as Runtime;

use super::files::{Entry, Files, Handle};
use super::pending;
use super::remote::Result;
use super::tree::Job;
use crate::client_files::message::{
    Attributes, CONTENT, Changes, FileKind, How, Replace, Time, When,
};
use crate::client_paths::LINK;

/// Threads that take requests of the kernel.
const THREADS: usize = 4;

/// Requests of the kernel at a time that no program waits for, such as reading
/// ahead.
const BACKGROUND: u16 = 64;

/// How often a request that takes long looks if its program was killed (W7).
const LOOK: Duration = Duration::from_millis(100);

type Names = Arc<super::tree::Names>;

/// What a file handle of the kernel stands for.
#[derive(Clone)]
enum Open {
    File(Arc<Handle>),
    /// The list as it was at the first read, so that no name comes twice.
    Folder(Arc<Mutex<Option<Names>>>),
}

#[derive(Default)]
struct Opens {
    last: AtomicU64,
    open: Mutex<HashMap<u64, Open>>,
}

impl Opens {
    fn lock(&self) -> MutexGuard<'_, HashMap<u64, Open>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn add(&self, open: Open) -> FileHandle {
        let number = self.last.fetch_add(1, Ordering::Relaxed) + 1;
        self.lock().insert(number, open);
        FileHandle(number)
    }

    fn file(&self, handle: FileHandle) -> Result<Arc<Handle>> {
        match self.lock().get(&handle.0) {
            Some(Open::File(handle)) => Ok(handle.clone()),
            _ => Err(rustix::io::Errno::BADF),
        }
    }
}

struct Mount {
    files: Arc<Files>,
    opens: Arc<Opens>,
    runtime: Runtime,
    is_over: Arc<AtomicBool>,
}

/// A mount that is there until the kernel or [`super::Mounts`] ends it.
pub(super) struct Mounted {
    _session: fuser::BackgroundSession,
    is_over: Arc<AtomicBool>,
}

/// Mounts the files at this folder. It must not run on a thread of the runtime.
///
/// No program learns by `readlink` what a link says. The kernel asks the same thing
/// when it follows a link, each time again, because the mount does not let it keep
/// the answer (`FUSE_CACHE_SYMLINKS`). So no link leads a program out of the mount
/// (F6). vmlab reads them with [`LINK`].
pub(super) fn mount(files: &Arc<Files>, at: &Path, runtime: Runtime) -> io::Result<Mounted> {
    let mut config = Config::default();
    config.mount_options = vec![
        MountOption::FSName("vmlab".into()),
        MountOption::Subtype("vmlab-client".into()),
        MountOption::NoSuid,
        MountOption::NoDev,
    ];
    config.n_threads = Some(THREADS);
    config.clone_fd = true;
    let is_over = Arc::new(AtomicBool::new(false));
    runtime.spawn(pending::watch(Arc::downgrade(&files.pending)));
    let mount = Mount {
        files: files.clone(),
        opens: Arc::default(),
        runtime,
        is_over: is_over.clone(),
    };
    let session = Session::new(mount, at, &config)?.spawn()?;
    let notifier = session.notifier();
    let drop = move |job: &Job| drop_known(&notifier, job);
    let _ = files.dropper.set(Box::new(drop));
    Ok(Mounted {
        _session: session,
        is_over,
    })
}

impl Mounted {
    /// The kernel has ended it, for example for another program.
    pub fn is_over(&self) -> bool {
        self.is_over.load(Ordering::SeqCst)
    }
}

/// An error means that the kernel does not know it, which is as good.
fn drop_known(notifier: &Notifier, job: &Job) {
    let _ = match job {
        Job::Name(parent, name) => {
            let parent = INodeNo(*parent);
            match notifier.expire_entry(parent, name) {
                Err(error) if error.raw_os_error() == Some(nix::libc::ENOTSUP) => {
                    notifier.inval_entry(parent, name)
                }
                done => done,
            }
        }
        Job::Attributes(number) => notifier.inval_inode(INodeNo(*number), -1, 0),
        Job::Content(number) => notifier.inval_inode(INodeNo(*number), 0, 0),
    };
}

fn error(of: rustix::io::Errno) -> Errno {
    Errno::from_i32(of.raw_os_error())
}

fn system_time(of: Time) -> SystemTime {
    let seconds = Duration::from_secs(of.seconds.unsigned_abs());
    let whole = match of.seconds < 0 {
        true => UNIX_EPOCH.checked_sub(seconds),
        false => UNIX_EPOCH.checked_add(seconds),
    };
    let nanoseconds = Duration::from_nanos(of.nanoseconds.into());
    let time = whole.and_then(|whole| whole.checked_add(nanoseconds));
    time.unwrap_or(UNIX_EPOCH)
}

fn when(of: TimeOrNow) -> When {
    let time = match of {
        TimeOrNow::Now => return When::Now,
        TimeOrNow::SpecificTime(time) => time,
    };
    When::At(match time.duration_since(UNIX_EPOCH) {
        Ok(after) => Time {
            seconds: after.as_secs() as i64,
            nanoseconds: after.subsec_nanos(),
        },
        Err(before) => {
            // The nanoseconds always go forward.
            let before = before.duration();
            let part = before.subsec_nanos();
            Time {
                seconds: -(before.as_secs() as i64) - i64::from(part > 0),
                nanoseconds: (1_000_000_000 - part) % 1_000_000_000,
            }
        }
    })
}

fn file_type(of: FileKind) -> FileType {
    match of {
        FileKind::File => FileType::RegularFile,
        FileKind::Folder => FileType::Directory,
        FileKind::Link => FileType::Symlink,
        FileKind::Socket => FileType::Socket,
        FileKind::Pipe => FileType::NamedPipe,
        FileKind::CharacterDevice => FileType::CharDevice,
        FileKind::BlockDevice => FileType::BlockDevice,
    }
}

/// All files belong to the account of the mount (D9).
fn file_attributes(number: u64, of: &Attributes) -> FileAttr {
    FileAttr {
        ino: INodeNo(number),
        size: of.size,
        blocks: of.blocks,
        atime: system_time(of.accessed),
        mtime: system_time(of.modified),
        ctime: system_time(of.changed),
        crtime: system_time(of.created),
        kind: file_type(of.kind),
        perm: of.mode,
        nlink: of.links,
        uid: rustix::process::geteuid().as_raw(),
        gid: rustix::process::getegid().as_raw(),
        rdev: 0,
        blksize: 4096,
        flags: 0,
    }
}

fn how(flags: OpenFlags) -> How {
    let (read, write) = match flags.acc_mode() {
        OpenAccMode::O_RDONLY => (true, false),
        OpenAccMode::O_WRONLY => (false, true),
        OpenAccMode::O_RDWR => (true, true),
    };
    let has = |flag| flags.0 & flag != 0;
    How {
        read,
        write,
        empty: has(nix::libc::O_TRUNC) && write,
        create: has(nix::libc::O_CREAT),
        new: has(nix::libc::O_CREAT) && has(nix::libc::O_EXCL),
    }
}

/// The program was killed or is gone. The kernel lets it go only when its
/// request has an answer.
fn is_killed(pid: u32) -> bool {
    let Ok(status) = std::fs::read_to_string(format!("/proc/{pid}/status")) else {
        return true;
    };
    let field = |name: &str| status.lines().find_map(|line| line.strip_prefix(name));
    let is_pending = |name| {
        let signals = field(name).and_then(|text| u64::from_str_radix(text.trim(), 16).ok());
        signals.is_some_and(|signals| signals >> (nix::libc::SIGKILL - 1) & 1 == 1)
    };
    if is_pending("SigPnd:") || is_pending("ShdPnd:") {
        return true;
    }
    // One that ends closes its files, and has no signal any more. The flags are
    // the seventh field after the name, which can have any character in it.
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    let flags = stat
        .rsplit_once(')')
        .and_then(|(_, rest)| rest.split_whitespace().nth(6));
    let flags = flags.and_then(|flags| flags.parse::<u64>().ok());
    flags.is_some_and(|flags| flags & 4 != 0)
}

/// Samba gives an error of `close` to the guest, and Windows shows it to no program.
/// So a write of `smbd` has to fail itself (G8). Its processes are `smbd[<guest>]`.
/// One that cannot be seen could be it.
fn must_confirm(pid: u32) -> bool {
    let name = std::fs::read(format!("/proc/{pid}/comm"));
    name.is_ok_and(|name| name.starts_with(b"smbd")) || pid == 0
}

async fn killed(pid: u32) {
    // 0 is the kernel itself, or a program that is not in sight.
    if pid == 0 {
        std::future::pending::<()>().await;
    }
    loop {
        tokio::time::sleep(LOOK).await;
        if is_killed(pid) {
            return;
        }
    }
}

impl Mount {
    /// Runs the work and answers. A program that is killed gets its answer at
    /// once, and the work goes on to its end without it.
    fn run<T: Send + 'static>(
        &self,
        request: &Request,
        kind: &'static str,
        work: impl Future<Output = Result<T>> + Send + 'static,
        answer: impl FnOnce(Result<T>) + Send + 'static,
    ) {
        let pid = request.pid();
        let place = self.files.pending.add(request.request_id().0, kind);
        self.runtime.spawn(async move {
            let mut work = Box::pin(work);
            let result = tokio::select! {
                biased;
                result = &mut work => Some(result),
                () = killed(pid) => None,
            };
            match result {
                Some(result) => {
                    answer(result);
                    drop(place);
                }
                None => {
                    answer(Err(rustix::io::Errno::INTR));
                    drop(place);
                    // What it opened is dropped here.
                    let _ = work.await;
                }
            }
        });
    }

    fn run_empty(
        &self,
        request: &Request,
        kind: &'static str,
        work: impl Future<Output = Result<()>> + Send + 'static,
        reply: ReplyEmpty,
    ) {
        self.run(request, kind, work, |result| match result {
            Ok(()) => reply.ok(),
            Err(of) => reply.error(error(of)),
        });
    }

    /// A new entry at this place.
    fn run_entry(
        &self,
        request: &Request,
        kind: &'static str,
        (parent, name): (u64, &OsStr),
        work: impl Future<Output = Result<Entry>> + Send + 'static,
        reply: ReplyEntry,
    ) {
        let (files, name) = (self.files.clone(), name.to_owned());
        self.run(request, kind, work, move |result| match result {
            Ok(entry) => answer_entry(&files, parent, &name, &entry, reply),
            Err(of) => reply.error(error(of)),
        });
    }

    fn names(
        &self,
        node: u64,
        handle: FileHandle,
        offset: u64,
    ) -> impl Future<Output = Result<Names>> + Send + 'static {
        let open = self.opens.lock().get(&handle.0).cloned();
        let files = self.files.clone();
        async move {
            let Some(Open::Folder(snapshot)) = open else {
                return Err(rustix::io::Errno::BADF);
            };
            let present = snapshot
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            match present {
                Some(names) if offset > 0 => Ok(names),
                _ => {
                    let names: Names = Arc::new(files.list(node).await?);
                    let mut snapshot = snapshot.lock().unwrap_or_else(PoisonError::into_inner);
                    *snapshot = Some(names.clone());
                    Ok(names)
                }
            }
        }
    }
}

fn answer_entry(files: &Files, parent: u64, name: &OsStr, entry: &Entry, reply: ReplyEntry) {
    let name_left = files.show(parent, name, entry);
    let attributes = file_attributes(entry.number, &entry.attributes);
    reply.entry_with_ttls(
        &entry.attributes_left,
        &name_left,
        &attributes,
        Generation(0),
    );
}

/// `.` and `..` come first, with the offsets 1 and 2.
const DOTS: u64 = 2;

impl Filesystem for Mount {
    fn init(&mut self, _: &Request, config: &mut KernelConfig) -> io::Result<()> {
        // Never the write-back cache of the kernel: with it a change on the client
        // would not be seen (D3).
        for flag in [
            InitFlags::FUSE_AUTO_INVAL_DATA,
            InitFlags::FUSE_ATOMIC_O_TRUNC,
            InitFlags::FUSE_DO_READDIRPLUS,
            InitFlags::FUSE_READDIRPLUS_AUTO,
            InitFlags::FUSE_PARALLEL_DIROPS,
        ] {
            // One that the kernel does not offer only makes it slower.
            let _ = config.add_capabilities(flag);
        }
        // Never `FUSE_CACHE_SYMLINKS`: the kernel would follow what it keeps (F6).
        let _ = config.set_max_write(CONTENT as u32);
        let _ = config.set_max_readahead(CONTENT as u32);
        let _ = config.set_max_background(BACKGROUND);
        Ok(())
    }

    fn destroy(&self) {
        self.is_over.store(true, Ordering::SeqCst);
    }

    fn lookup(&self, request: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEntry) {
        let (files, name) = (self.files.clone(), name.to_owned());
        let work = {
            let (files, name) = (files.clone(), name.clone());
            async move { files.look_up(parent.0, &name).await }
        };
        self.run(request, "lookup", work, move |result| match result {
            Ok(Ok(entry)) => answer_entry(&files, parent.0, &name, &entry, reply),
            Ok(Err(left)) if left.is_zero() => reply.error(Errno::ENOENT),
            Ok(Err(left)) => {
                // The number 0 says that the name is not there, for so long.
                let left = files.show_gone(parent.0, &name, left);
                let nothing = Attributes {
                    kind: FileKind::File,
                    mode: 0,
                    links: 0,
                    size: 0,
                    blocks: 0,
                    device: 0,
                    inode: 0,
                    accessed: Time::default(),
                    modified: Time::default(),
                    changed: Time::default(),
                    created: Time::default(),
                };
                let nothing = file_attributes(0, &nothing);
                reply.entry_with_ttls(&Duration::ZERO, &left, &nothing, Generation(0));
            }
            Err(of) => reply.error(error(of)),
        });
    }

    fn forget(&self, _: &Request, node: INodeNo, count: u64) {
        self.files.hide(node.0, count);
    }

    fn getattr(&self, request: &Request, node: INodeNo, _: Option<FileHandle>, reply: ReplyAttr) {
        let files = self.files.clone();
        let work = async move { files.attributes(node.0).await };
        self.run(request, "getattr", work, move |result| match result {
            Ok((attributes, left)) => reply.attr(&left, &file_attributes(node.0, &attributes)),
            Err(of) => reply.error(error(of)),
        });
    }

    fn statx(
        &self,
        _: &Request,
        _: INodeNo,
        _: Option<FileHandle>,
        _: StatxMask,
        reply: ReplyStatx,
    ) {
        reply.error(Errno::ENOSYS);
    }

    fn setattr(
        &self,
        request: &Request,
        node: INodeNo,
        changes: SetAttr,
        handle: Option<FileHandle>,
        _: bool,
        reply: ReplyAttr,
    ) {
        let SetAttr {
            mode,
            uid,
            gid,
            size,
            atime,
            mtime,
            ..
        } = changes;
        let _: Option<BsdFileFlags> = changes.flags;
        // The client says nothing of its owners, so there is only one here (D9).
        let is_own = uid.is_none_or(|uid| uid == rustix::process::geteuid().as_raw())
            && gid.is_none_or(|gid| gid == rustix::process::getegid().as_raw());
        if !is_own {
            return reply.error(Errno::EPERM);
        }
        let handle = handle.and_then(|handle| self.opens.file(handle).ok());
        let files = self.files.clone();
        let changes = Changes {
            size,
            mode: mode.map(|mode| mode.bits() & 0o7777),
            accessed: atime.map(when),
            modified: mtime.map(when),
        };
        let work = async move {
            match changes == Changes::default() {
                true => files.attributes(node.0).await,
                false if Files::is_root(node.0) => Err(rustix::io::Errno::ACCESS),
                false => files.change_attributes(node.0, handle, changes).await,
            }
        };
        self.run(request, "setattr", work, move |result| match result {
            Ok((attributes, left)) => reply.attr(&left, &file_attributes(node.0, &attributes)),
            Err(of) => reply.error(error(of)),
        });
    }

    fn readlink(&self, _: &Request, _: INodeNo, reply: ReplyData) {
        reply.error(Errno::ELOOP);
    }

    fn mknod(
        &self,
        request: &Request,
        parent: INodeNo,
        name: &OsStr,
        kind: FileType,
        mode: Mode,
        _: Mode,
        _: u32,
        _: Owner,
        _: &[SecurityContext<'_>],
        reply: ReplyEntry,
    ) {
        // Only normal files (F13).
        if kind != FileType::RegularFile {
            return reply.error(Errno::EPERM);
        }
        let (files, own) = (self.files.clone(), name.to_owned());
        let work = async move {
            let how = How {
                write: true,
                create: true,
                new: true,
                ..How::default()
            };
            let place = (parent.0, own.as_os_str());
            let (entry, handle) = files
                .create(place, how, mode.bits() & 0o7777, false)
                .await?;
            files.release(handle);
            Ok(entry)
        };
        self.run_entry(request, "mknod", (parent.0, name), work, reply);
    }

    fn mkdir(
        &self,
        request: &Request,
        parent: INodeNo,
        name: &OsStr,
        mode: Mode,
        _: Mode,
        _: Owner,
        _: &[SecurityContext<'_>],
        reply: ReplyEntry,
    ) {
        let (files, own) = (self.files.clone(), name.to_owned());
        let mode = mode.bits() & 0o7777;
        let work = async move { files.make_folder((parent.0, &own), mode).await };
        self.run_entry(request, "mkdir", (parent.0, name), work, reply);
    }

    fn unlink(&self, request: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEmpty) {
        let (files, name) = (self.files.clone(), name.to_owned());
        let work = async move { files.remove((parent.0, &name), false).await };
        self.run_empty(request, "unlink", work, reply);
    }

    fn rmdir(&self, request: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEmpty) {
        let (files, name) = (self.files.clone(), name.to_owned());
        let work = async move { files.remove((parent.0, &name), true).await };
        self.run_empty(request, "rmdir", work, reply);
    }

    fn symlink(
        &self,
        request: &Request,
        parent: INodeNo,
        name: &OsStr,
        target: &Path,
        _: Owner,
        _: &[SecurityContext<'_>],
        reply: ReplyEntry,
    ) {
        let (files, own, target) = (self.files.clone(), name.to_owned(), target.to_owned());
        let work = async move { files.make_link((parent.0, &own), &target).await };
        self.run_entry(request, "symlink", (parent.0, name), work, reply);
    }

    fn rename(
        &self,
        request: &Request,
        parent: INodeNo,
        name: &OsStr,
        new_parent: INodeNo,
        new_name: &OsStr,
        flags: RenameFlags,
        _: Option<Owner>,
        reply: ReplyEmpty,
    ) {
        let replace = match flags {
            flags if flags.is_empty() => Replace::Yes,
            RenameFlags::RENAME_NOREPLACE => Replace::No,
            RenameFlags::RENAME_EXCHANGE => Replace::Exchange,
            _ => return reply.error(Errno::EINVAL),
        };
        let files = self.files.clone();
        let (name, new_name) = (name.to_owned(), new_name.to_owned());
        let work = async move {
            files
                .rename((parent.0, &name), (new_parent.0, &new_name), replace)
                .await
        };
        self.run_empty(request, "rename", work, reply);
    }

    fn link(
        &self,
        request: &Request,
        node: INodeNo,
        parent: INodeNo,
        name: &OsStr,
        reply: ReplyEntry,
    ) {
        let (files, own) = (self.files.clone(), name.to_owned());
        let work = async move { files.add_name(node.0, (parent.0, &own)).await };
        self.run_entry(request, "link", (parent.0, name), work, reply);
    }

    fn open(&self, request: &Request, node: INodeNo, flags: OpenFlags, _: bool, reply: ReplyOpen) {
        let (files, opens) = (self.files.clone(), self.opens.clone());
        let how = how(flags);
        let must_confirm = how.write && must_confirm(request.pid());
        let work = async move { files.open(node.0, how, must_confirm).await };
        self.run(request, "open", work, move |result| match result {
            Ok((handle, can_keep)) => {
                let mut flags = FopenFlags::empty();
                if can_keep {
                    flags |= FopenFlags::FOPEN_KEEP_CACHE;
                }
                // Its `close` has no write to wait for, and no error to report.
                if !how.write {
                    flags |= FopenFlags::FOPEN_NOFLUSH;
                }
                reply.opened(opens.add(Open::File(handle)), flags);
            }
            Err(of) => reply.error(error(of)),
        });
    }

    fn create(
        &self,
        request: &Request,
        parent: INodeNo,
        name: &OsStr,
        mode: Mode,
        _: Mode,
        flags: OpenFlags,
        _: bool,
        _: Owner,
        _: &[SecurityContext<'_>],
        reply: ReplyCreate,
    ) {
        let (files, opens, name) = (self.files.clone(), self.opens.clone(), name.to_owned());
        let work = {
            let (files, name) = (files.clone(), name.clone());
            let how = How {
                create: true,
                ..how(flags)
            };
            let mode = mode.bits() & 0o7777;
            let must_confirm = must_confirm(request.pid());
            async move {
                files
                    .create((parent.0, &name), how, mode, must_confirm)
                    .await
            }
        };
        self.run(request, "create", work, move |result| match result {
            Ok((entry, handle)) => {
                let name_left = files.show(parent.0, &name, &entry);
                reply.created_with_ttls(
                    &entry.attributes_left,
                    &name_left,
                    &file_attributes(entry.number, &entry.attributes),
                    Generation(0),
                    opens.add(Open::File(handle)),
                    FopenFlags::empty(),
                );
            }
            Err(of) => reply.error(error(of)),
        });
    }

    fn read(
        &self,
        request: &Request,
        _: INodeNo,
        handle: FileHandle,
        offset: u64,
        size: u32,
        _: OpenFlags,
        _: Option<LockOwner>,
        reply: ReplyData,
    ) {
        let handle = self.opens.file(handle);
        let files = self.files.clone();
        let work = async move { files.read(&*handle?, offset, size).await };
        self.run(request, "read", work, |result| match result {
            Ok(content) => reply.data(&content),
            Err(of) => reply.error(error(of)),
        });
    }

    fn write(
        &self,
        request: &Request,
        _: INodeNo,
        handle: FileHandle,
        offset: u64,
        content: &[u8],
        write_flags: WriteFlags,
        flags: OpenFlags,
        _: Option<LockOwner>,
        reply: ReplyWrite,
    ) {
        let handle = self.opens.file(handle);
        let files = self.files.clone();
        let size = content.len() as u32;
        let content = content.to_vec();
        // A page of a mapped file has its place, however the file was opened (D8).
        let is_page = write_flags.contains(WriteFlags::FUSE_WRITE_CACHE);
        let append = flags.0 & nix::libc::O_APPEND != 0 && !is_page;
        let must_sync = flags.0 & nix::libc::O_DSYNC != 0 && !is_page;
        let work = async move {
            files
                .write(&handle?, offset, content, append, must_sync)
                .await
        };
        self.run(request, "write", work, move |result| match result {
            Ok(()) => reply.written(size),
            Err(of) => reply.error(error(of)),
        });
    }

    fn flush(
        &self,
        request: &Request,
        _: INodeNo,
        handle: FileHandle,
        _: LockOwner,
        reply: ReplyEmpty,
    ) {
        let handle = self.opens.file(handle);
        let files = self.files.clone();
        self.run_empty(
            request,
            "flush",
            async move { files.flush(&*handle?, false).await },
            reply,
        );
    }

    fn release(
        &self,
        _: &Request,
        _: INodeNo,
        handle: FileHandle,
        _: OpenFlags,
        _: Option<LockOwner>,
        _: bool,
        reply: ReplyEmpty,
    ) {
        let open = self.opens.lock().remove(&handle.0);
        if let Some(Open::File(handle)) = open {
            self.files.release(handle);
        }
        reply.ok();
    }

    fn fsync(
        &self,
        request: &Request,
        _: INodeNo,
        handle: FileHandle,
        content_only: bool,
        reply: ReplyEmpty,
    ) {
        let handle = self.opens.file(handle);
        let files = self.files.clone();
        self.run_empty(
            request,
            "fsync",
            async move { files.sync(&*handle?, content_only).await },
            reply,
        );
    }

    fn opendir(&self, _: &Request, node: INodeNo, _: OpenFlags, reply: ReplyOpen) {
        let flags = match self.files.open_folder(node.0) {
            true => FopenFlags::FOPEN_CACHE_DIR | FopenFlags::FOPEN_KEEP_CACHE,
            false => FopenFlags::empty(),
        };
        reply.opened(self.opens.add(Open::Folder(Arc::default())), flags);
    }

    fn readdir(
        &self,
        request: &Request,
        node: INodeNo,
        handle: FileHandle,
        offset: u64,
        mut reply: ReplyDirectory,
    ) {
        let work = self.names(node.0, handle, offset);
        self.run(request, "readdir", work, move |result| {
            let names = match result {
                Ok(names) => names,
                Err(of) => return reply.error(error(of)),
            };
            for (place, name) in [(0, "."), (1, "..")] {
                if offset <= place && reply.add(node, place + 1, FileType::Directory, name) {
                    return reply.ok();
                }
            }
            let start = offset.saturating_sub(DOTS);
            for (place, (name, number, kind)) in (0..).zip(names.iter()).skip(start as usize) {
                let next: u64 = place + DOTS + 1;
                if reply.add(INodeNo(*number), next, file_type(*kind), name) {
                    break;
                }
            }
            reply.ok();
        });
    }

    fn readdirplus(
        &self,
        request: &Request,
        node: INodeNo,
        handle: FileHandle,
        offset: u64,
        mut reply: ReplyDirectoryPlus,
    ) {
        let work = self.names(node.0, handle, offset);
        let files = self.files.clone();
        self.run(request, "readdirplus", work, move |result| {
            let names = match result {
                Ok(names) => names,
                Err(of) => return reply.error(error(of)),
            };
            for (place, name) in [(0, "."), (1, "..")] {
                let kind = FileType::Directory;
                if offset <= place && reply.add_without_attr(node, place + 1, kind, name) {
                    return reply.ok();
                }
            }
            let start = offset.saturating_sub(DOTS);
            for (place, (name, number, kind)) in (0..).zip(names.iter()).skip(start as usize) {
                let next: u64 = place + DOTS + 1;
                let is_full = match files.listed_entry(node.0, name, *number) {
                    Some(entry) => {
                        // Before the kernel has it, or it could let go of it first.
                        let name_left = files.show(node.0, name, &entry);
                        let attributes = file_attributes(*number, &entry.attributes);
                        let left = &entry.attributes_left;
                        let is_full = reply.add_with_ttls(
                            next,
                            name,
                            left,
                            &name_left,
                            &attributes,
                            Generation(0),
                        );
                        if is_full {
                            files.hide(*number, 1);
                        }
                        is_full
                    }
                    None => reply.add_without_attr(INodeNo(*number), next, file_type(*kind), name),
                };
                if is_full {
                    break;
                }
            }
            reply.ok();
        });
    }

    fn releasedir(
        &self,
        _: &Request,
        _: INodeNo,
        handle: FileHandle,
        _: OpenFlags,
        reply: ReplyEmpty,
    ) {
        self.opens.lock().remove(&handle.0);
        reply.ok();
    }

    fn fsyncdir(
        &self,
        request: &Request,
        node: INodeNo,
        _: FileHandle,
        _: bool,
        reply: ReplyEmpty,
    ) {
        let files = self.files.clone();
        self.run_empty(
            request,
            "fsyncdir",
            async move { files.sync_folder(node.0).await },
            reply,
        );
    }

    fn statfs(&self, request: &Request, node: INodeNo, reply: ReplyStatfs) {
        let files = self.files.clone();
        let work = async move { files.space(node.0).await };
        self.run(request, "statfs", work, |result| match result {
            Ok(of) => {
                let block = of.block.clamp(1, u32::MAX.into()) as u32;
                let (files, free) = (of.files, of.free_files);
                reply.statfs(
                    of.blocks,
                    of.free,
                    of.available,
                    files,
                    free,
                    block,
                    255,
                    block,
                );
            }
            Err(of) => reply.error(error(of)),
        });
    }

    fn access(&self, request: &Request, node: INodeNo, mask: AccessFlags, reply: ReplyEmpty) {
        let files = self.files.clone();
        let work = async move {
            let (of, _) = files.attributes(node.0).await?;
            // The client decides at the access itself. This is what the rights of
            // the file tell before it, for example if it can be run.
            let is_wrong = mask.contains(AccessFlags::W_OK) && of.mode & 0o222 == 0
                || mask.contains(AccessFlags::X_OK) && of.mode & 0o111 == 0;
            match is_wrong {
                true => Err(rustix::io::Errno::ACCESS),
                false => Ok(()),
            }
        };
        self.run_empty(request, "access", work, reply);
    }

    fn lseek(
        &self,
        request: &Request,
        _: INodeNo,
        handle: FileHandle,
        offset: u64,
        whence: Whence,
        reply: ReplyLseek,
    ) {
        let hole = match whence {
            Whence::Data => false,
            Whence::Hole => true,
        };
        let handle = self.opens.file(handle);
        let files = self.files.clone();
        let work = async move { files.seek(&*handle?, offset, hole).await };
        self.run(request, "lseek", work, |result| match result {
            Ok(offset) => reply.offset(offset),
            Err(of) => reply.error(error(of)),
        });
    }

    // ---- Not supported ---------------------------------------------------

    fn setxattr(
        &self,
        _: &Request,
        _: INodeNo,
        _: &OsStr,
        _: &[u8],
        _: XattrFlags,
        _: u32,
        _: bool,
        reply: ReplyEmpty,
    ) {
        // The kernel then asks one time and not before each write (D13).
        reply.error(Errno::ENOSYS);
    }

    fn getxattr(
        &self,
        request: &Request,
        node: INodeNo,
        name: &OsStr,
        size: u32,
        reply: ReplyXattr,
    ) {
        // Never `ENOSYS`: the kernel would not ask again, also not for this one.
        if name != LINK {
            return reply.error(Errno::ENODATA);
        }
        let files = self.files.clone();
        let work = async move { files.read_link(node.0).await };
        self.run(request, "getxattr", work, move |result| match result {
            Ok(target) => {
                let target = target.as_os_str().as_encoded_bytes();
                match target.len() as u32 {
                    len if size == 0 => reply.size(len),
                    len if len > size => reply.error(Errno::ERANGE),
                    _ => reply.data(target),
                }
            }
            Err(of) => reply.error(error(of)),
        });
    }

    fn listxattr(&self, _: &Request, _: INodeNo, _: u32, reply: ReplyXattr) {
        reply.error(Errno::ENOSYS);
    }

    fn removexattr(&self, _: &Request, _: INodeNo, _: &OsStr, reply: ReplyEmpty) {
        reply.error(Errno::ENOSYS);
    }

    fn bmap(&self, _: &Request, _: INodeNo, _: u32, _: u64, reply: ReplyBmap) {
        reply.error(Errno::ENOSYS);
    }

    fn ioctl(
        &self,
        _: &Request,
        _: INodeNo,
        _: FileHandle,
        _: IoctlFlags,
        _: u32,
        _: &[u8],
        _: u32,
        reply: ReplyIoctl,
    ) {
        reply.error(Errno::ENOTTY);
    }

    fn poll(
        &self,
        _: &Request,
        _: INodeNo,
        _: FileHandle,
        _: fuser::PollEvents,
        _: Option<fuser::PollNotifier>,
        reply: ReplyPoll,
    ) {
        reply.error(Errno::ENOSYS);
    }

    fn fallocate(
        &self,
        _: &Request,
        _: INodeNo,
        _: FileHandle,
        _: u64,
        _: u64,
        _: FallocateFlags,
        reply: ReplyEmpty,
    ) {
        reply.error(Errno::EOPNOTSUPP);
    }

    fn copy_file_range(
        &self,
        _: &Request,
        _: INodeNo,
        _: FileHandle,
        _: u64,
        _: INodeNo,
        _: FileHandle,
        _: u64,
        _: u64,
        _: CopyFileRangeFlags,
        reply: ReplyCopyFileRange,
    ) {
        reply.error(Errno::ENOSYS);
    }

    fn tmpfile(
        &self,
        _: &Request,
        _: INodeNo,
        _: Mode,
        _: Mode,
        _: OpenFlags,
        _: bool,
        _: Owner,
        _: &[SecurityContext<'_>],
        reply: ReplyCreate,
    ) {
        reply.error(Errno::EOPNOTSUPP);
    }

    fn syncfs(&self, _: &Request, _: INodeNo, reply: ReplyEmpty) {
        reply.error(Errno::ENOSYS);
    }
}
