//! A passthrough FUSE filesystem rooted at a host directory.
//!
//! Safety model: every inode carries an `O_PATH` descriptor for its file and
//! the path it was reached by, one component at a time. [`FileSystem::lookup`]
//! opens exactly one more component with `O_NOFOLLOW` under the parent's
//! descriptor, so a guest can never make the server traverse a path it did
//! not vet name by name: `..`, absolute paths, multi-component names and
//! symlink traversal cannot escape the root. Symlinks are served as their
//! own inodes; the guest resolves their targets inside its own tree.
//!
//! Read-only shares refuse every mutating operation with `EROFS`.
//!
//! The session state — open inodes with their paths and lookup counts, open
//! file and directory handles — serialises into the snapshot format
//! ([`PassthroughFs::save_state`]) and restores by re-walking each recorded
//! path from the root, the way virtiofsd's `find-paths` migration mode does.
//! A path that no longer exists restores as a dead inode answering `ENOENT`.
//!
//! Inode numbers are the server's own (`st_ino` is mapped onto them), so the
//! host may renumber its files under us without confusing the guest. One host
//! file is one inode whatever name reaches it: two hard links share their
//! number, and so the guest's one length and one page cache. A name the host
//! gave to another file leads to another inode.
//!
//! The host tree changes under the guest, so the guest must never own a
//! file's length: the server does not offer the writeback cache, under which
//! a guest ignores every length and mtime the server reports.
//!
//! The guest keeps an inode until it drops it from its own caches, which is
//! long after it stopped using it, so the session holds descriptors for a
//! bounded number of inodes only. The least recently used ones without an
//! open handle go idle: they keep their node id, path and lookup count, give
//! their descriptors up, and are walked again from the root, component by
//! component, at their next use. An idle inode whose path no longer leads to
//! the same host file answers `ESTALE`.

use std::collections::HashMap;
use std::ffi::{CStr, CString, OsStr};
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use parking_lot::Mutex;

use crate::virtio::fs::fuse::abi::fuse_abi::{CreateIn, FsOptions, ROOT_ID, stat64};
use crate::virtio::fs::fuse::filesystem::{
    Context, DirEntry, Entry, FileSystem, OpenOptions, SetattrValid, ZeroCopyReader, ZeroCopyWriter,
};

/// How long the guest may cache attributes and entries before revalidating.
/// Short, like virtiofsd's defaults, because the host tree can change under
/// the guest.
const TIMEOUT: Duration = Duration::from_secs(1);

/// Snapshot format magic: "IPFS" (in-process fs).
const MAGIC: u32 = 0x5346_5049;

// Bound guest-held descriptors per share: the inodes that hold descriptors
// and the open handles, each. Tests exercise the same admission paths with a
// smaller budget.
#[cfg(not(test))]
const SESSION_LIMIT: usize = 4096;
#[cfg(test)]
const SESSION_LIMIT: usize = 32;
// Bound the inodes the guest holds that have given their descriptors up
// ([`Idle`]). Such an inode costs its path and a few words, so this limit is
// about memory and is far above what a guest caches of an ordinary tree.
#[cfg(not(test))]
const IDLE_LIMIT: usize = 1 << 20;
#[cfg(test)]
const IDLE_LIMIT: usize = 64;
// Bound the further names remembered for one inode. A name over the limit is
// forgotten, not refused: the next LOOKUP of it finds the inode by its host
// file again.
const LINK_LIMIT: usize = 16;
const INITIAL_REQUEST_LIMIT: usize = super::fuse::server::MAX_BUFFER_SIZE as usize + 4096;

/// A passthrough filesystem serving `root` on the host. Clones share one
/// session, so the device and its FUSE server observe the same inodes.
#[derive(Clone)]
pub struct PassthroughFs {
    root: PathBuf,
    read_only: bool,
    inner: std::sync::Arc<Mutex<Session>>,
    request_limit: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

/// Everything the guest has made the server remember.
struct Session {
    /// Set only by a snapshot of a guest that negotiated the writeback cache
    /// when the server still offered it. That guest keeps using it until it
    /// mounts the share again, and its handles must serve it.
    writeback_cache: bool,
    /// `O_PATH` descriptors by inode; the root holds the share directory.
    /// At most `SESSION_LIMIT` of them.
    inodes: HashMap<u64, Inode>,
    /// Inodes the guest still holds whose descriptors were given up to make
    /// room. The guest sends FORGET when it drops an inode from its own
    /// caches, not when it stops using it, so a walk over a large tree
    /// leaves far more inodes with the guest than the server may keep open.
    /// [`Session::wake`] opens one again by its path.
    idle: HashMap<u64, Idle>,
    /// Counts uses of inodes; the least recently used go idle first.
    clock: u64,
    /// Live path → inode, so repeat lookups of one file share one guest
    /// inode and one attribute cache. Open and idle inodes alike. Every path
    /// here is the `path` or one of the `links` of its inode.
    by_path: HashMap<PathBuf, u64>,
    /// The host's (device, inode) → inode, for regular files only: the hard
    /// links of one file share one guest inode. An entry of an idle inode is
    /// a hint until one of its paths is seen to lead there.
    by_host: HashMap<(u64, u64), u64>,
    /// READDIR takes no lookup reference, so FORGET cannot bound these
    /// reservations. Rotate two batches to keep recent listings across
    /// a rollover. Only a LOOKUP makes a number part of snapshot state.
    listed: [HashMap<PathBuf, u64>; 2],
    /// Open files and directories by handle.
    handles: HashMap<u64, Handle>,
    /// Open handle counts by inode, so FORGET is constant-time.
    handles_by_inode: HashMap<u64, usize>,
    next_ino: u64,
    next_handle: u64,
}

/// One guest-known file. `fd` is an `O_PATH` handle on the inode; `path` is
/// its location under the root at lookup time, moved along by every guest
/// rename (the snapshot form). The parent's `O_PATH` descriptor and the own
/// name serve the `*at` syscalls, which `O_PATH` descriptors alone cannot
/// express (fchmod, readlink, truncate...).
struct Inode {
    fd: OwnedFd,
    parent: OwnedFd,
    name: Vec<u8>,
    path: PathBuf,
    /// Further paths of the same file, at most `LINK_LIMIT`.
    links: Vec<PathBuf>,
    kind: FileKind,
    /// The host's (device, inode) of `fd`; `None` on a dead inode.
    host: Option<(u64, u64)>,
    /// LOOKUP and READDIRPLUS references not yet cancelled by FORGET.
    lookups: u64,
    /// Set when a restored path no longer exists; every access answers
    /// `ENOENT` until the guest forgets the inode.
    dead: bool,
    /// The session clock at the last use.
    used: u64,
}

/// A guest-known file without descriptors: what is needed to open it again
/// and to tell that it is the same file.
struct Idle {
    path: PathBuf,
    /// Further paths of the same file, at most `LINK_LIMIT`.
    links: Vec<PathBuf>,
    kind: FileKind,
    lookups: u64,
    dead: bool,
    /// The host's (device, inode) when the descriptors were given up.
    /// `None` after a restore that did not find the path.
    host: Option<(u64, u64)>,
}

/// An open file or directory.
struct Handle {
    ino: u64,
    kind: HandleKind,
}

enum HandleKind {
    File {
        // A restored handle keeps its ID even when its file cannot be reopened.
        file: Option<File>,
        flags: i32,
        /// Path under the root at open time, for the snapshot.
        path: PathBuf,
    },
    Dir {
        /// The directory stream, opened by the first READDIR (and again
        /// after a restore). The handle holds no entries: every request
        /// reads its own from the host, so a handle costs one descriptor
        /// whatever the size of the directory.
        dir: Option<File>,
        /// The cookie the stream stands at, when that is known. A request
        /// at another offset seeks first.
        position: Option<u64>,
    },
}

/// One directory entry as getdents64 served it.
struct HostDirent {
    /// The host's inode number of the entry. At a mount point it is that of
    /// the directory below the mount.
    ino: u64,
    name: Vec<u8>,
    d_type: u8,
    /// The host's `d_off`: the cookie that resumes after this entry.
    cookie: u64,
}

/// The most one getdents64 call reads for a request.
const DIR_BATCH_MAX: usize = 64 << 10;
/// The least: room for any one record (19 bytes and a 255-byte name).
const DIR_BATCH_MIN: usize = 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum FileKind {
    File,
    Dir,
    Symlink,
    Other,
}

impl PassthroughFs {
    /// Open the share rooted at `root`, which must be an existing
    /// directory. `read_only` refuses all mutating operations.
    pub fn new(root: PathBuf, read_only: bool) -> io::Result<Self> {
        let fd = open_path(&root, libc::O_PATH | libc::O_DIRECTORY)?;
        let host = host_of(&fstat(fd.as_raw_fd())?);
        Ok(Self {
            root: root.canonicalize().unwrap_or(root),
            read_only,
            request_limit: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(
                INITIAL_REQUEST_LIMIT,
            )),
            inner: std::sync::Arc::new(Mutex::new(Session {
                writeback_cache: false,
                inodes: HashMap::from([(
                    ROOT_ID,
                    Inode {
                        parent: fd
                            .try_clone()
                            .expect("the share root clones its own descriptor"),
                        fd,
                        name: Vec::new(),
                        path: PathBuf::new(),
                        links: Vec::new(),
                        kind: FileKind::Dir,
                        host: Some(host),
                        lookups: 1,
                        dead: false,
                        used: 0,
                    },
                )]),
                idle: HashMap::new(),
                clock: 0,
                by_path: [(PathBuf::new(), ROOT_ID)].into(),
                by_host: HashMap::new(),
                listed: Default::default(),
                handles: HashMap::new(),
                handles_by_inode: HashMap::new(),
                next_ino: ROOT_ID + 1,
                next_handle: 1,
            })),
        })
    }

    /// The host directory this filesystem serves.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Whether mutating operations are refused.
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// Largest negotiated payload plus the FUSE header allowance. Before
    /// INIT (or on a fresh restore), use the server's absolute maximum.
    pub fn request_limit(&self) -> usize {
        self.request_limit
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Serialise the session: every inode with its path and lookup count,
    /// every open handle with the path it was opened at.
    pub fn save_state(&self) -> Vec<u8> {
        let session = self.inner.lock();
        let mut out = Vec::with_capacity(64);
        out.extend_from_slice(&MAGIC.to_le_bytes());
        out.push(2); // format version
        out.push(u8::from(session.writeback_cache));
        // An idle inode is saved like an open one: a restore re-walks paths
        // either way.
        let mut inodes: Vec<(u64, u64, FileKind, &Path)> = session
            .inodes
            .iter()
            .map(|(ino, inode)| (*ino, inode.lookups, inode.kind, inode.path.as_path()))
            .chain(
                session
                    .idle
                    .iter()
                    .map(|(ino, idle)| (*ino, idle.lookups, idle.kind, idle.path.as_path())),
            )
            .collect();
        inodes.sort_by_key(|(ino, ..)| *ino);
        out.extend_from_slice(&(inodes.len() as u32).to_le_bytes());
        for (ino, lookups, kind, path) in inodes {
            let path = path.as_os_str().as_bytes();
            out.extend_from_slice(&ino.to_le_bytes());
            out.extend_from_slice(&lookups.to_le_bytes());
            out.push(match kind {
                FileKind::File => 0,
                FileKind::Dir => 1,
                FileKind::Symlink => 2,
                FileKind::Other => 3,
            });
            out.extend_from_slice(&(path.len() as u32).to_le_bytes());
            out.extend_from_slice(path);
        }
        out.extend_from_slice(&(session.handles.len() as u32).to_le_bytes());
        let mut handles: Vec<(&u64, &Handle)> = session.handles.iter().collect();
        handles.sort_by_key(|(h, _)| **h);
        for (handle, open) in handles {
            out.extend_from_slice(&handle.to_le_bytes());
            out.extend_from_slice(&open.ino.to_le_bytes());
            match &open.kind {
                HandleKind::File { flags, path, .. } => {
                    out.push(0);
                    out.extend_from_slice(&(*flags as u32).to_le_bytes());
                    let path = path.as_os_str().as_bytes();
                    out.extend_from_slice(&(path.len() as u32).to_le_bytes());
                    out.extend_from_slice(path);
                }
                HandleKind::Dir { .. } => out.push(1),
            }
        }
        out.extend_from_slice(&session.next_ino.to_le_bytes());
        out.extend_from_slice(&session.next_handle.to_le_bytes());
        out
    }

    /// Replace the session with one rebuilt from [`Self::save_state`] bytes:
    /// every inode is re-walked from the root, every file handle reopened at
    /// its recorded path (creation flags stripped), every directory handle
    /// reset to its start. A missing path becomes a dead inode; an open file
    /// that vanished keeps its handle ID and answers `ESTALE` on I/O.
    pub fn restore_state(&self, state: &[u8]) -> io::Result<()> {
        let err = || io::Error::new(io::ErrorKind::InvalidData, "bad passthrough state");
        if state.len() < 10 || u32::from_le_bytes(state[0..4].try_into().unwrap()) != MAGIC {
            return Err(err());
        }
        let (writeback_cache, mut cur) = match state[4] {
            // Version 1 did not record negotiated writeback. Preserve its
            // host append behavior when restoring those sessions.
            1 => (false, 5usize),
            2 => match state[5] {
                0 => (false, 6),
                1 => (true, 6),
                _ => return Err(err()),
            },
            version => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("unsupported passthrough state version {version}"),
                ));
            }
        };
        let mut take = |len: usize| -> io::Result<&[u8]> {
            let end = cur.checked_add(len).ok_or_else(err)?;
            let slice = state.get(cur..end).ok_or_else(err)?;
            cur = end;
            Ok(slice)
        };
        let root_fd = self.inner.lock().inodes[&ROOT_ID].fd.try_clone()?;

        let count = u32::from_le_bytes(take(4)?.try_into().unwrap()) as usize;
        if count > SESSION_LIMIT + IDLE_LIMIT {
            return Err(err());
        }
        let mut fresh = Session {
            writeback_cache,
            inodes: HashMap::new(),
            idle: HashMap::new(),
            clock: 0,
            by_path: HashMap::new(),
            by_host: HashMap::new(),
            listed: Default::default(),
            handles: HashMap::new(),
            handles_by_inode: HashMap::new(),
            next_ino: ROOT_ID + 1,
            next_handle: 1,
        };
        for _ in 0..count {
            let ino = u64::from_le_bytes(take(8)?.try_into().unwrap());
            let lookups = u64::from_le_bytes(take(8)?.try_into().unwrap());
            let kind = match take(1)?[0] {
                0 => FileKind::File,
                1 => FileKind::Dir,
                2 => FileKind::Symlink,
                3 => FileKind::Other,
                _ => return Err(err()),
            };
            let len = u32::from_le_bytes(take(4)?.try_into().unwrap()) as usize;
            let path = PathBuf::from(OsStr::from_bytes(take(len)?));
            if fresh.inodes.contains_key(&ino) || fresh.idle.contains_key(&ino) {
                return Err(err());
            }
            if ino == ROOT_ID {
                if !path.as_os_str().is_empty() {
                    return Err(err());
                }
                fresh.by_path.insert(PathBuf::new(), ino);
                let fd = root_fd.try_clone()?;
                let parent = fd.try_clone()?;
                let host = host_of(&fstat(fd.as_raw_fd())?);
                fresh.inodes.insert(
                    ino,
                    Inode {
                        fd,
                        parent,
                        name: Vec::new(),
                        path,
                        links: Vec::new(),
                        kind: FileKind::Dir,
                        host: Some(host),
                        lookups,
                        dead: false,
                        used: 0,
                    },
                );
                continue;
            }
            // Re-walk the recorded path one component at a time from the
            // root: a snapshot is data at rest, not a trusted guest.
            let walked = match walk(&root_fd, &path) {
                Ok((fd, parent, name)) => {
                    let st = fstat(fd.as_raw_fd())?;
                    (kind_of(st.st_mode) == kind).then(|| (fd, parent, name, host_of(&st)))
                }
                Err(_) => None,
            };
            let host = walked.as_ref().map(|(.., host)| *host);
            if kind == FileKind::File
                && let Some(host) = host
            {
                fresh.by_host.insert(host, ino);
            }
            if fresh.inodes.len() >= SESSION_LIMIT {
                // No descriptor is left for this one. It restores idle and
                // is walked again when the guest uses it, or when a handle
                // below names it.
                fresh.by_path.insert(path.clone(), ino);
                fresh.idle.insert(
                    ino,
                    Idle {
                        path,
                        links: Vec::new(),
                        kind,
                        lookups,
                        dead: false,
                        host,
                    },
                );
                continue;
            }
            let alive = walked.is_some();
            if alive {
                fresh.by_path.insert(path.clone(), ino);
            }
            let (fd, parent, name) = match walked {
                Some((fd, parent, name, _)) => (fd, parent, name),
                None => (root_fd.try_clone()?, root_fd.try_clone()?, Vec::new()),
            };
            fresh.inodes.insert(
                ino,
                Inode {
                    fd,
                    parent,
                    name,
                    path,
                    links: Vec::new(),
                    kind,
                    host,
                    lookups,
                    dead: !alive,
                    used: 0,
                },
            );
        }

        let count = u32::from_le_bytes(take(4)?.try_into().unwrap()) as usize;
        if count > SESSION_LIMIT {
            return Err(err());
        }
        for _ in 0..count {
            let handle = u64::from_le_bytes(take(8)?.try_into().unwrap());
            let ino = u64::from_le_bytes(take(8)?.try_into().unwrap());
            if fresh.handles.contains_key(&handle) {
                return Err(err());
            }
            if !fresh.inodes.contains_key(&ino) {
                if !fresh.idle.contains_key(&ino) {
                    return Err(err());
                }
                // A handle needs its inode open. One that cannot be walked
                // is dead, as a missing path is above.
                if fresh.wake(ino, 0).is_err()
                    && let Some(idle) = fresh.idle.get_mut(&ino)
                {
                    idle.dead = true;
                }
            }
            let kind = match take(1)?[0] {
                0 => {
                    let flags = host_open_flags(i32::from_le_bytes(take(4)?.try_into().unwrap()));
                    let len = u32::from_le_bytes(take(4)?.try_into().unwrap()) as usize;
                    let path = PathBuf::from(OsStr::from_bytes(take(len)?));
                    let file = match fresh.inodes.get(&ino) {
                        Some(inode) if !inode.dead => {
                            open_for_guest(&inode.fd, flags, writeback_cache).ok()
                        }
                        _ => None,
                    };
                    HandleKind::File { file, flags, path }
                }
                1 => HandleKind::Dir {
                    dir: None,
                    position: None,
                },
                _ => return Err(err()),
            };
            fresh.handles.insert(handle, Handle { ino, kind });
            // Counted at once: a later wake must not take this inode's
            // descriptors.
            *fresh.handles_by_inode.entry(ino).or_default() += 1;
        }
        fresh.next_ino = u64::from_le_bytes(take(8)?.try_into().unwrap());
        fresh.next_handle = u64::from_le_bytes(take(8)?.try_into().unwrap());
        if cur != state.len() {
            return Err(err());
        }
        *self.inner.lock() = fresh;
        Ok(())
    }

    fn refuse_writes(&self) -> io::Result<()> {
        if self.read_only {
            Err(io::Error::from_raw_os_error(libc::EROFS))
        } else {
            Ok(())
        }
    }
}

impl FileSystem for PassthroughFs {
    type Inode = u64;
    type Handle = u64;

    fn init(&self, capable: FsOptions) -> io::Result<FsOptions> {
        // Never WRITEBACK_CACHE: with it the guest keeps the length and the
        // mtime of a file it knows and ignores the ones the host has, for as
        // long as it holds the inode. Without it the guest takes both over
        // when the attributes expire (`TIMEOUT`), drops its cached pages when
        // either changed (AUTO_INVAL_DATA), and writes through.
        let want = FsOptions::ASYNC_READ
            | FsOptions::AUTO_INVAL_DATA
            | FsOptions::DO_READDIRPLUS
            | FsOptions::READDIRPLUS_AUTO
            | FsOptions::PARALLEL_DIROPS
            | FsOptions::ABORT_ERROR
            | FsOptions::MAX_PAGES
            | FsOptions::CACHE_SYMLINKS
            | FsOptions::BIG_WRITES;
        let enabled = want & capable;
        self.inner.lock().writeback_cache = false;
        let payload = if enabled.intersects(FsOptions::BIG_WRITES | FsOptions::MAX_PAGES) {
            super::fuse::server::MAX_BUFFER_SIZE as usize
        } else {
            4096
        };
        self.request_limit
            .store(payload + 4096, std::sync::atomic::Ordering::Relaxed);
        Ok(enabled)
    }

    fn destroy(&self) {
        let mut session = self.inner.lock();
        // Keep the pinned share root so reset also works after a host rename.
        session.inodes.retain(|&ino, _| ino == ROOT_ID);
        session.idle.clear();
        session.by_path.retain(|_, ino| *ino == ROOT_ID);
        session.by_host.clear();
        session.listed = Default::default();
        session.handles.clear();
        session.handles_by_inode.clear();
        session.next_ino = ROOT_ID + 1;
        session.next_handle = 1;
        session.writeback_cache = false;
        self.request_limit
            .store(INITIAL_REQUEST_LIMIT, std::sync::atomic::Ordering::Relaxed);
    }

    fn lookup(&self, _ctx: &Context, parent: u64, name: &CStr) -> io::Result<Entry> {
        let mut session = self.inner.lock();
        session.wake(parent, 0)?;
        let parent = live_inode(&session, parent)?;
        if parent.kind != FileKind::Dir {
            return Err(io::Error::from_raw_os_error(libc::ENOTDIR));
        }
        let bytes = checked_name(name)?;
        let fd = openat(&parent.fd, bytes, libc::O_PATH | libc::O_NOFOLLOW)?;
        let st = fstat(fd.as_raw_fd())?;
        let path = parent.path.join(OsStr::from_bytes(bytes));
        let dirfd = parent.fd.try_clone()?;
        session.entry_for(path, fd, dirfd, bytes, kind_of(st.st_mode), &st)
    }

    fn forget(&self, _ctx: &Context, inode: u64, count: u64) {
        self.inner.lock().forget_one(inode, count);
    }

    fn batch_forget(&self, _ctx: &Context, requests: Vec<(u64, u64)>) {
        let mut session = self.inner.lock();
        for (inode, count) in requests {
            session.forget_one(inode, count);
        }
    }

    fn getattr(
        &self,
        _ctx: &Context,
        inode: u64,
        handle: Option<u64>,
    ) -> io::Result<(stat64, Duration)> {
        let mut session = self.inner.lock();
        let by_handle = handle
            .and_then(|handle| session.handles.get(&handle))
            .is_some_and(|open| matches!(open.kind, HandleKind::File { .. }));
        if !by_handle {
            session.wake(inode, 0)?;
        }
        let fd = if let Some(handle) = handle
            && let Some(open) = session.handles.get(&handle)
            && let HandleKind::File { file, .. } = &open.kind
        {
            file.as_ref()
                .ok_or_else(|| io::Error::from_raw_os_error(libc::ESTALE))?
                .as_raw_fd()
        } else {
            live_inode(&session, inode)?.fd.as_raw_fd()
        };
        let mut st = fstat(fd)?;
        st.st_ino = inode;
        Ok((st, TIMEOUT))
    }

    fn setattr(
        &self,
        _ctx: &Context,
        inode: u64,
        attr: stat64,
        handle: Option<u64>,
        valid: SetattrValid,
    ) -> io::Result<(stat64, Duration)> {
        self.refuse_writes()?;
        let mut session = self.inner.lock();
        session.wake(inode, 0)?;
        let state = live_inode(&session, inode)?;
        let open = match handle {
            Some(handle) => Some(session.open_file_of(inode, handle)?),
            None => None,
        };
        if valid.contains(SetattrValid::SIZE)
            && kind_of(fstat(state.fd.as_raw_fd())?.st_mode) != FileKind::File
        {
            return Err(io::Error::from_raw_os_error(libc::EINVAL));
        }
        if valid.contains(SetattrValid::MODE) {
            fchmodat(&state.fd, attr.st_mode)?;
        }
        if valid.intersects(SetattrValid::UID | SetattrValid::GID) {
            fchownat(&state.fd, valid, &attr)?;
        }
        if valid.contains(SetattrValid::SIZE) {
            // ftruncate(2) asks for a writable descriptor, not for a
            // writable file: a handle the guest opened for writing carries
            // the truncation whatever the mode of the file is now. Without
            // one the reopen applies the mode, as truncate(2) does.
            match open.filter(|file| opened_for_writing(file)) {
                Some(file) => ftruncate(file, attr.st_size)?,
                None => truncateat(&state.fd, attr.st_size)?,
            }
        }
        if valid.intersects(SetattrValid::ATIME | SetattrValid::MTIME) {
            utimensat(&state.fd, valid, &attr)?;
        }
        let mut st = fstat(state.fd.as_raw_fd())?;
        st.st_ino = inode;
        Ok((st, TIMEOUT))
    }

    fn readlink(&self, _ctx: &Context, inode: u64) -> io::Result<Vec<u8>> {
        let mut session = self.inner.lock();
        session.wake(inode, 0)?;
        let inode = live_inode(&session, inode)?;
        if inode.kind != FileKind::Symlink {
            return Err(io::Error::from_raw_os_error(libc::EINVAL));
        }
        // readlinkat on the parent's descriptor: one component, never a
        // traversal, and unlike the /proc fd link it spells the target.
        let mut target = vec![0u8; libc::PATH_MAX as usize];
        // SAFETY: `cname` is NUL-terminated and `target` is writable for
        // its length; the fd is owned.
        let n = unsafe {
            libc::readlinkat(
                inode.parent.as_raw_fd(),
                cname(&inode.name).as_ptr(),
                target.as_mut_ptr().cast(),
                target.len(),
            )
        };
        if n < 0 {
            let error = io::Error::last_os_error();
            return match error.raw_os_error() {
                Some(libc::ELOOP) => hidden_target(&inode.fd).ok_or(error),
                _ => Err(error),
            };
        }
        target.truncate(n as usize);
        Ok(target)
    }

    fn symlink(
        &self,
        _ctx: &Context,
        target: &CStr,
        parent: u64,
        name: &CStr,
    ) -> io::Result<Entry> {
        self.refuse_writes()?;
        let mut session = self.inner.lock();
        session.wake(parent, 0)?;
        let parent = live_inode(&session, parent)?;
        if parent.kind != FileKind::Dir {
            return Err(io::Error::from_raw_os_error(libc::ENOTDIR));
        }
        let bytes = checked_name(name)?;
        let path = parent.path.join(OsStr::from_bytes(bytes));
        symlinkat(target, &parent.fd, bytes)?;
        let fd = openat(&parent.fd, bytes, libc::O_PATH | libc::O_NOFOLLOW)?;
        let st = fstat(fd.as_raw_fd())?;
        let dirfd = parent.fd.try_clone()?;
        session.entry_for(path, fd, dirfd, bytes, FileKind::Symlink, &st)
    }

    fn mknod(
        &self,
        _ctx: &Context,
        parent: u64,
        name: &CStr,
        mode: u32,
        rdev: u32,
        _umask: u32,
    ) -> io::Result<Entry> {
        self.refuse_writes()?;
        if !matches!(mode & libc::S_IFMT, libc::S_IFREG | libc::S_IFSOCK) {
            return Err(io::Error::from_raw_os_error(libc::EPERM));
        }
        let mut session = self.inner.lock();
        session.wake(parent, 0)?;
        let parent = live_inode(&session, parent)?;
        if parent.kind != FileKind::Dir {
            return Err(io::Error::from_raw_os_error(libc::ENOTDIR));
        }
        let bytes = checked_name(name)?;
        let path = parent.path.join(OsStr::from_bytes(bytes));
        mknodat(&parent.fd, bytes, mode as libc::mode_t, rdev as libc::dev_t)?;
        let fd = openat(&parent.fd, bytes, libc::O_PATH | libc::O_NOFOLLOW)?;
        let st = fstat(fd.as_raw_fd())?;
        let dirfd = parent.fd.try_clone()?;
        session.entry_for(path, fd, dirfd, bytes, kind_of(st.st_mode), &st)
    }

    fn mkdir(
        &self,
        _ctx: &Context,
        parent: u64,
        name: &CStr,
        mode: u32,
        _umask: u32,
    ) -> io::Result<Entry> {
        self.refuse_writes()?;
        let mut session = self.inner.lock();
        session.wake(parent, 0)?;
        let parent = live_inode(&session, parent)?;
        if parent.kind != FileKind::Dir {
            return Err(io::Error::from_raw_os_error(libc::ENOTDIR));
        }
        let bytes = checked_name(name)?;
        let path = parent.path.join(OsStr::from_bytes(bytes));
        mkdirat(&parent.fd, bytes, mode as libc::mode_t)?;
        let fd = openat(&parent.fd, bytes, libc::O_PATH | libc::O_NOFOLLOW)?;
        let st = fstat(fd.as_raw_fd())?;
        let dirfd = parent.fd.try_clone()?;
        session.entry_for(path, fd, dirfd, bytes, FileKind::Dir, &st)
    }

    fn unlink(&self, _ctx: &Context, parent: u64, name: &CStr) -> io::Result<()> {
        self.refuse_writes()?;
        let mut session = self.inner.lock();
        session.wake(parent, 0)?;
        let parent = live_inode(&session, parent)?;
        let bytes = checked_name(name)?;
        let path = parent.path.join(OsStr::from_bytes(bytes));
        unlinkat(&parent.fd, bytes, false)?;
        // The inode stays with the guest until FORGET and its last handle,
        // but it no longer owns the name: whatever is created there next is
        // another file and gets another node id.
        // A file with another known name keeps that one.
        if let Some(ino) = session.by_path.remove(&path) {
            session.drop_name(ino, &path);
        }
        for batch in &mut session.listed {
            batch.remove(&path);
        }
        Ok(())
    }

    fn rmdir(&self, _ctx: &Context, parent: u64, name: &CStr) -> io::Result<()> {
        self.refuse_writes()?;
        let mut session = self.inner.lock();
        session.wake(parent, 0)?;
        let parent = live_inode(&session, parent)?;
        let bytes = checked_name(name)?;
        let path = parent.path.join(OsStr::from_bytes(bytes));
        unlinkat(&parent.fd, bytes, true)?;
        // As in `unlink`. The host removed an empty directory, so a path
        // still recorded below it names a file that is gone as well.
        session.take_subtree(&path);
        Ok(())
    }

    fn rename(
        &self,
        _ctx: &Context,
        parent: u64,
        name: &CStr,
        newparent: u64,
        newname: &CStr,
        flags: u32,
    ) -> io::Result<()> {
        self.refuse_writes()?;
        let mut session = self.inner.lock();
        // Both stay open: the second wake must not make room with the first.
        session.wake(parent, 0)?;
        session.wake(newparent, parent)?;
        let parent = live_inode(&session, parent)?;
        let newparent = live_inode(&session, newparent)?;
        if parent.kind != FileKind::Dir || newparent.kind != FileKind::Dir {
            return Err(io::Error::from_raw_os_error(libc::ENOTDIR));
        }
        let name = checked_name(name)?;
        let newname = checked_name(newname)?;
        let from = parent.path.join(OsStr::from_bytes(name));
        let to = newparent.path.join(OsStr::from_bytes(newname));
        // Cloned before the rename: once the host has moved the file, the
        // session must be able to follow it without a step that can fail.
        let dir = parent.fd.try_clone()?;
        let newdir = newparent.fd.try_clone()?;
        // rename(2) does nothing, and succeeds, when both names are links
        // of one file. Then neither name moved.
        let same_file = flags & libc::RENAME_EXCHANGE == 0
            && matches!(
                (host_identity(&dir, name), host_identity(&newdir, newname)),
                (Some(a), Some(b)) if a == b
            );
        renameat2(&dir, name, &newdir, newname, flags)?;
        if from == to || same_file {
            return Ok(());
        }
        if flags & libc::RENAME_EXCHANGE != 0 {
            let moved = session.take_subtree(&from);
            let back = session.take_subtree(&to);
            session.place_subtree(moved, &to, newdir, newname);
            session.place_subtree(back, &from, dir, name);
        } else {
            // Whatever the destination name held is replaced: its inodes
            // stay with the guest until FORGET, but no longer own the name.
            session.take_subtree(&to);
            let moved = session.take_subtree(&from);
            session.place_subtree(moved, &to, newdir, newname);
        }
        Ok(())
    }

    fn link(
        &self,
        _ctx: &Context,
        inode: u64,
        newparent: u64,
        newname: &CStr,
    ) -> io::Result<Entry> {
        self.refuse_writes()?;
        let mut session = self.inner.lock();
        // Both stay open: the second wake must not make room with the first.
        session.wake(inode, 0)?;
        session.wake(newparent, inode)?;
        let inode = live_inode(&session, inode)?;
        let newparent = live_inode(&session, newparent)?;
        if newparent.kind != FileKind::Dir {
            return Err(io::Error::from_raw_os_error(libc::ENOTDIR));
        }
        let bytes = checked_name(newname)?;
        linkat(&inode.fd, &newparent.fd, bytes)?;
        let fd = openat(&newparent.fd, bytes, libc::O_PATH | libc::O_NOFOLLOW)?;
        let st = fstat(fd.as_raw_fd())?;
        let path = newparent.path.join(OsStr::from_bytes(bytes));
        let dirfd = newparent.fd.try_clone()?;
        session.entry_for(path, fd, dirfd, bytes, kind_of(st.st_mode), &st)
    }

    fn open(
        &self,
        _ctx: &Context,
        inode: u64,
        flags: u32,
        _fuse_flags: u32,
    ) -> io::Result<(Option<u64>, OpenOptions, Option<u32>)> {
        let mut session = self.inner.lock();
        let handle = session.open_file(self.read_only, inode, flags as i32)?;
        Ok((Some(handle), OpenOptions::empty(), None))
    }

    fn create(
        &self,
        _ctx: &Context,
        parent: u64,
        name: &CStr,
        args: CreateIn,
    ) -> io::Result<(Entry, Option<u64>, OpenOptions, Option<u32>)> {
        self.refuse_writes()?;
        let mut session = self.inner.lock();
        session.check_handle_capacity()?;
        // Room for the new inode before the host creates anything, and not
        // at the cost of the parent.
        session.wake(parent, 0)?;
        session.make_room(parent)?;
        let parent = live_inode(&session, parent)?;
        if parent.kind != FileKind::Dir {
            return Err(io::Error::from_raw_os_error(libc::ENOTDIR));
        }
        let bytes = checked_name(name)?;
        let writeback = session.writeback_cache;
        let flags = host_open_flags(args.flags as i32);
        // EXCL makes creation atomic. Existing names are vetted with
        // O_PATH|NOFOLLOW and opened through that fd, never by name again.
        // A file this call creates opens for reading whatever its mode is.
        let file = match createat(
            &parent.fd,
            bytes,
            readable_flags(flags, writeback) | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW,
            args.mode,
        ) {
            Ok(file) => file,
            Err(e)
                if e.raw_os_error() == Some(libc::EEXIST)
                    && args.flags as i32 & libc::O_EXCL == 0 =>
            {
                let fd = openat(&parent.fd, bytes, libc::O_PATH | libc::O_NOFOLLOW)?;
                let file = open_for_guest(&fd, flags, writeback)?;
                if args.flags as i32 & libc::O_TRUNC != 0 {
                    file.set_len(0)?;
                }
                file
            }
            Err(e) => return Err(e),
        };
        let path = parent.path.join(OsStr::from_bytes(bytes));
        let fd = open_path(
            Path::new(&format!("/proc/self/fd/{}", file.as_raw_fd())),
            libc::O_PATH,
        )?;
        let st = fstat(fd.as_raw_fd())?;
        let dirfd = parent.fd.try_clone()?;
        let entry = session.entry_for(path.clone(), fd, dirfd, bytes, kind_of(st.st_mode), &st)?;
        let handle = session.insert_file_handle(entry.inode, file, flags, path)?;
        Ok((entry, Some(handle), OpenOptions::empty(), None))
    }

    fn read(
        &self,
        _ctx: &Context,
        inode: u64,
        handle: u64,
        w: &mut dyn ZeroCopyWriter,
        size: u32,
        offset: u64,
        _lock_owner: Option<u64>,
        _flags: u32,
    ) -> io::Result<usize> {
        let session = self.inner.lock();
        let mut file = session.open_file_of(inode, handle)?;
        // The reply carries the header too: never claim more than the
        // writable descriptors hold.
        let size = (size as usize).min(w.available_bytes());
        w.write_from(&mut file, size, offset)
    }

    fn write(
        &self,
        _ctx: &Context,
        inode: u64,
        handle: u64,
        r: &mut dyn ZeroCopyReader,
        size: u32,
        offset: u64,
        _lock_owner: Option<u64>,
        delayed_write: bool,
        flags: u32,
        _fuse_flags: u32,
    ) -> io::Result<usize> {
        // The open already refuses write flags on a read-only share; this
        // guards a handle restored into a share that became read-only.
        self.refuse_writes()?;
        let session = self.inner.lock();
        let mut file = session.open_file_of(inode, handle)?;
        // A dirty page has its own offset even on an append handle. With
        // negotiated writeback the guest owns all offsets, including EOF.
        if !delayed_write && !session.writeback_cache && flags as i32 & libc::O_APPEND != 0 {
            if size > super::fuse::server::MAX_BUFFER_SIZE {
                return Err(io::Error::from_raw_os_error(libc::EINVAL));
            }
            let mut data = vec![0; size as usize];
            r.read_exact(&mut data)?;
            let iov = libc::iovec {
                iov_base: data.as_mut_ptr().cast(),
                iov_len: data.len(),
            };
            let _append = Appending::on(file)?;
            // SAFETY: the file and the single buffer live through the call.
            // RWF_APPEND selects EOF atomically with respect to other writers.
            let n = unsafe { libc::pwritev2(file.as_raw_fd(), &iov, 1, 0, libc::RWF_APPEND) };
            return usize::try_from(n).map_err(|_| io::Error::last_os_error());
        }
        r.read_to(&mut file, size as usize, offset)
    }

    fn flush(&self, _ctx: &Context, inode: u64, handle: u64, _lock_owner: u64) -> io::Result<()> {
        // The guest closes the file. A local host file has nothing to flush,
        // but a file system over a network can still have writes on the way,
        // and reports their errors at close(2).
        let session = self.inner.lock();
        match session.open_file_of(inode, handle) {
            Ok(file) if opened_for_writing(file) => close_a_copy(file),
            // Nothing was written, or a restore did not find the file again.
            _ => Ok(()),
        }
    }

    fn fsync(&self, _ctx: &Context, inode: u64, datasync: bool, handle: u64) -> io::Result<()> {
        let session = self.inner.lock();
        let file = session.open_file_of(inode, handle)?;
        fsync(file.as_raw_fd(), datasync)
    }

    fn release(
        &self,
        _ctx: &Context,
        inode: u64,
        _flags: u32,
        handle: u64,
        _flush: bool,
        _flock_release: bool,
        _lock_owner: Option<u64>,
    ) -> io::Result<()> {
        self.inner.lock().forget_handle(inode, handle);
        Ok(())
    }

    fn statfs(&self, _ctx: &Context, _inode: u64) -> io::Result<libc::statvfs64> {
        let session = self.inner.lock();
        let root = live_inode(&session, ROOT_ID)?;
        // SAFETY: statvfs64 is a POD struct; zeroing is its init.
        let mut st: libc::statvfs64 = unsafe { std::mem::zeroed() };
        // SAFETY: `st` is an out-parameter of statvfs(2); the fd is owned.
        if unsafe { libc::fstatvfs64(root.fd.as_raw_fd(), &mut st) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(st)
    }

    fn opendir(
        &self,
        _ctx: &Context,
        inode: u64,
        flags: u32,
    ) -> io::Result<(Option<u64>, OpenOptions)> {
        {
            let mut session = self.inner.lock();
            session.wake(inode, 0)?;
            let inode = live_inode(&session, inode)?;
            if inode.kind != FileKind::Dir {
                return Err(io::Error::from_raw_os_error(libc::ENOTDIR));
            }
        }
        if flags as i32 & libc::O_ACCMODE != libc::O_RDONLY
            || flags as i32 & (libc::O_TRUNC | libc::O_APPEND | libc::O_CREAT) != 0
        {
            self.refuse_writes()?;
        }
        let mut session = self.inner.lock();
        session.check_handle_capacity()?;
        let handle = session.next_handle;
        session.next_handle += 1;
        session.handles.insert(
            handle,
            Handle {
                ino: inode,
                kind: HandleKind::Dir {
                    dir: None,
                    position: None,
                },
            },
        );
        *session.handles_by_inode.entry(inode).or_default() += 1;
        Ok((Some(handle), OpenOptions::empty()))
    }

    fn readdir(
        &self,
        _ctx: &Context,
        inode: u64,
        handle: u64,
        size: u32,
        offset: u64,
        add_entry: &mut dyn FnMut(DirEntry) -> io::Result<usize>,
    ) -> io::Result<()> {
        let mut session = self.inner.lock();
        session.wake(inode, 0)?;
        let dir = live_inode(&session, inode)?;
        let dir_path = dir.path.clone();
        let dir_dev = dir.host.map(|(dev, _)| dev);
        // The cookie of an entry is the host's own: it resumes after that
        // entry. Each batch is bounded, so a request costs what it serves
        // and not the size of the directory.
        let mut used = 0usize;
        let mut position = offset;
        while used <= size as usize {
            let Some((entries, next)) =
                session.dir_batch(inode, handle, position, size as usize)?
            else {
                break;
            };
            position = next;
            for entry in &entries {
                if used > size as usize {
                    return Ok(());
                }
                let path = dir_path.join(OsStr::from_bytes(&entry.name));
                let ino = session.listed_inode(path, dir_dev, entry);
                match add_entry(DirEntry {
                    ino,
                    offset: entry.cookie,
                    type_: entry.d_type as u32,
                    name: &entry.name,
                }) {
                    Ok(0) => return Ok(()),
                    Ok(len) => used += len,
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(())
    }

    fn readdirplus(
        &self,
        _ctx: &Context,
        inode: u64,
        handle: u64,
        size: u32,
        offset: u64,
        add_entry: &mut dyn FnMut(DirEntry, Entry) -> io::Result<usize>,
    ) -> io::Result<()> {
        let mut session = self.inner.lock();
        // Every entry handed to `add_entry` carries one lookup the guest
        // answers with FORGET. A request that fails is answered with the
        // error alone, so the guest sees none of them: take them back.
        let mut served = Vec::new();
        let result = session.readdirplus(inode, handle, size, offset, &mut served, add_entry);
        if result.is_err() {
            for ino in served {
                session.forget_one(ino, 1);
            }
        }
        result
    }

    fn fsyncdir(&self, _ctx: &Context, inode: u64, datasync: bool, _handle: u64) -> io::Result<()> {
        let mut session = self.inner.lock();
        session.wake(inode, 0)?;
        let inode = live_inode(&session, inode)?;
        // O_PATH descriptors cannot be synced; reopen the directory.
        let dir = reopen(&inode.fd, libc::O_RDONLY | libc::O_DIRECTORY)?;
        fsync(dir.as_raw_fd(), datasync)
    }

    fn releasedir(&self, _ctx: &Context, inode: u64, _flags: u32, handle: u64) -> io::Result<()> {
        self.inner.lock().forget_handle(inode, handle);
        Ok(())
    }

    fn access(&self, _ctx: &Context, _inode: u64, _mask: u32) -> io::Result<()> {
        // Permission checking happens on each host syscall; the guest's own
        // mode bits are the policy it sees.
        Ok(())
    }

    fn lseek(
        &self,
        _ctx: &Context,
        inode: u64,
        handle: u64,
        offset: u64,
        whence: u32,
    ) -> io::Result<u64> {
        let session = self.inner.lock();
        let file = session.open_file_of(inode, handle)?;
        // SAFETY: lseek(2) on an owned fd; the return is the new offset.
        let out = unsafe { libc::lseek(file.as_raw_fd(), offset as i64, whence as i32) };
        if out < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(out as u64)
    }

    // xattrs, locks, ioctl and DAX stay unimplemented: the kernel takes the
    // ENOSYS defaults (no xattrs, local POSIX locks, no cache window).
}

impl Session {
    /// One FORGET: drop the inode when no lookup count and no handle keeps
    /// it.
    fn forget_one(&mut self, inode: u64, count: u64) {
        if inode == ROOT_ID {
            return;
        }
        let lookups = if let Some(state) = self.inodes.get_mut(&inode) {
            state.lookups = state.lookups.saturating_sub(count);
            state.lookups
        } else if let Some(idle) = self.idle.get_mut(&inode) {
            idle.lookups = idle.lookups.saturating_sub(count);
            idle.lookups
        } else {
            return;
        };
        if lookups != 0 || self.holds(inode) {
            return;
        }
        let (path, links, host) = match (self.inodes.remove(&inode), self.idle.remove(&inode)) {
            (Some(state), _) => (state.path, state.links, state.host),
            (None, Some(idle)) => (idle.path, idle.links, idle.host),
            (None, None) => return,
        };
        // Another inode may have taken a name after a rename, or the host
        // file after a restore.
        for path in links.into_iter().chain([path]) {
            if self.by_path.get(&path) == Some(&inode) {
                self.by_path.remove(&path);
            }
        }
        if let Some(host) = host
            && self.by_host.get(&host) == Some(&inode)
        {
            self.by_host.remove(&host);
        }
    }

    /// Mark the inode `ino` used and, when it is idle, give it its
    /// descriptors back by walking its path from the root, one component at
    /// a time as LOOKUP does. `ESTALE` when no path of it leads to the
    /// file the guest was given: the name was removed or replaced, or the
    /// host put another file there. The guest then looks the name up again.
    /// An inode the session does not know is left to [`live_inode`].
    ///
    /// Room is made by sending other inodes idle, never `keep`: the inode a
    /// caller woke before this one and still uses.
    fn wake(&mut self, ino: u64, keep: u64) -> io::Result<()> {
        self.clock += 1;
        if let Some(state) = self.inodes.get_mut(&ino) {
            state.used = self.clock;
            return Ok(());
        }
        let Some(idle) = self.idle.get(&ino) else {
            return Ok(());
        };
        if idle.dead {
            return Err(io::Error::from_raw_os_error(libc::ENOENT));
        }
        let stale = || io::Error::from_raw_os_error(libc::ESTALE);
        // A path names the inode that owns it now. An idle inode that lost
        // its name to an unlink or a rename has nothing to be found by.
        if self.by_path.get(&idle.path) != Some(&ino) {
            return Err(stale());
        }
        let root = &live_inode(self, ROOT_ID)?.fd;
        let mut found = None;
        for path in std::iter::once(&idle.path).chain(&idle.links) {
            match walk(root, path) {
                Ok((fd, parent, name)) => {
                    let st = fstat(fd.as_raw_fd())?;
                    let host = host_of(&st);
                    if kind_of(st.st_mode) == idle.kind && idle.host.is_none_or(|old| old == host) {
                        found = Some((fd, parent, name, host, path.clone()));
                        break;
                    }
                }
                Err(e) if name_is_gone(&e) => {}
                Err(e) => return Err(e),
            }
        }
        let (fd, parent, name, host, path) = found.ok_or_else(stale)?;
        // Out of the idle table first: with both tables full, this inode
        // and the one that goes idle for it change places.
        let idle = self.idle.remove(&ino).expect("looked up above");
        if let Err(e) = self.make_room(keep) {
            self.idle.insert(ino, idle);
            return Err(e);
        }
        if idle.kind == FileKind::File {
            self.by_host.entry(host).or_insert(ino);
        }
        self.inodes.insert(
            ino,
            Inode {
                fd,
                parent,
                name,
                path: idle.path,
                links: idle.links,
                kind: idle.kind,
                host: Some(host),
                lookups: idle.lookups,
                dead: false,
                used: self.clock,
            },
        );
        self.lead_with(ino, &path);
        Ok(())
    }

    /// Leave room for one more inode with descriptors: when the table is
    /// full, the least recently used inodes that can be found again by
    /// their path go idle, a batch at a time. An inode with an open handle,
    /// the root, `keep`, and an inode that lost its name (it can only be
    /// reached through its descriptor) keep theirs. `ENFILE` when none can
    /// go idle or the idle table is full.
    fn make_room(&mut self, keep: u64) -> io::Result<()> {
        if self.inodes.len() < SESSION_LIMIT {
            return Ok(());
        }
        let mut candidates: Vec<(u64, u64)> = self
            .inodes
            .iter()
            .filter(|(ino, state)| {
                **ino != ROOT_ID
                    && **ino != keep
                    && !self.holds(**ino)
                    && (state.dead || self.by_path.get(&state.path) == Some(*ino))
            })
            .map(|(ino, state)| (state.used, *ino))
            .collect();
        candidates.sort_unstable();
        let batch = (SESSION_LIMIT / 4)
            .max(1)
            .min(IDLE_LIMIT.saturating_sub(self.idle.len()));
        for (_, ino) in candidates.into_iter().take(batch) {
            let state = self.inodes.remove(&ino).expect("listed above");
            self.idle.insert(
                ino,
                Idle {
                    path: state.path,
                    links: state.links,
                    kind: state.kind,
                    lookups: state.lookups,
                    dead: state.dead,
                    host: state.host,
                },
            );
        }
        if self.inodes.len() >= SESSION_LIMIT {
            return Err(io::Error::from_raw_os_error(libc::ENFILE));
        }
        Ok(())
    }

    /// Record `path` as a name of the inode `ino`, taking it from the inode
    /// that had it.
    fn add_name(&mut self, ino: u64, path: PathBuf) {
        match self.by_path.insert(path.clone(), ino) {
            Some(old) if old == ino => return,
            Some(old) => self.drop_name(old, &path),
            None => {}
        }
        let (own, links) = match (self.inodes.get_mut(&ino), self.idle.get_mut(&ino)) {
            (Some(state), _) => (&mut state.path, &mut state.links),
            (None, Some(idle)) => (&mut idle.path, &mut idle.links),
            (None, None) => return,
        };
        if *own == path {
            return;
        }
        // An inode that lost its last name still has it in `path`.
        if self.by_path.get(own) != Some(&ino) {
            *own = path;
            return;
        }
        if links.len() >= LINK_LIMIT {
            self.by_path.remove(&links.remove(0));
        }
        links.push(path);
    }

    /// Make `path`, just seen to lead to the inode `ino`, its first name: the
    /// one a snapshot records. The host may have removed the others.
    fn lead_with(&mut self, ino: u64, path: &Path) {
        if let Some(state) = self.inodes.get_mut(&ino)
            && let Some(link) = state.links.iter_mut().find(|link| *link == path)
        {
            std::mem::swap(link, &mut state.path);
        }
    }

    /// The inode `ino` lost the name `path`, which the caller took out of
    /// `by_path`. Another name it has takes its place; after the last one
    /// `path` stays and `by_path` tells that it is gone.
    fn drop_name(&mut self, ino: u64, path: &Path) {
        let (own, links) = match (self.inodes.get_mut(&ino), self.idle.get_mut(&ino)) {
            (Some(state), _) => (&mut state.path, &mut state.links),
            (None, Some(idle)) => (&mut idle.path, &mut idle.links),
            (None, None) => return,
        };
        if own != path {
            links.retain(|link| link != path);
        } else if !links.is_empty() {
            *own = links.remove(0);
        }
    }

    /// Take the inode at `root` and every inode below it out of `by_path`,
    /// each with its path relative to `root`. The inodes themselves stay.
    fn take_subtree(&mut self, root: &Path) -> Vec<(PathBuf, u64)> {
        for batch in &mut self.listed {
            batch.retain(|path, _| !path.starts_with(root));
        }
        let paths: Vec<PathBuf> = self
            .by_path
            .keys()
            .filter(|path| path.starts_with(root))
            .cloned()
            .collect();
        paths
            .into_iter()
            .map(|path| {
                let ino = self.by_path.remove(&path).expect("key just listed");
                self.drop_name(ino, &path);
                let below = path.strip_prefix(root).expect("filtered on the prefix");
                (below.to_path_buf(), ino)
            })
            .collect()
    }

    /// Record a subtree from [`Self::take_subtree`] at `root`, the name
    /// `name` under the directory `parent`: a rename moved it there. Only
    /// the subtree's own top changes parent and name; everything below
    /// keeps both and changes path.
    fn place_subtree(
        &mut self,
        subtree: Vec<(PathBuf, u64)>,
        root: &Path,
        parent: OwnedFd,
        name: &[u8],
    ) {
        let mut parent = Some(parent);
        for (below, ino) in &subtree {
            let top = below.as_os_str().is_empty();
            let path = if top {
                root.to_path_buf()
            } else {
                root.join(below)
            };
            if top
                && let Some(state) = self.inodes.get_mut(ino)
                && let Some(parent) = parent.take()
            {
                state.parent = parent;
                state.name = name.to_vec();
            }
            self.add_name(*ino, path);
        }
        // An open handle records its path for the snapshot.
        for open in self.handles.values_mut() {
            if let HandleKind::File { path, .. } = &mut open.kind
                && subtree.iter().any(|(_, ino)| *ino == open.ino)
                && let Some(state) = self.inodes.get(&open.ino)
            {
                path.clone_from(&state.path);
            }
        }
    }

    fn holds(&self, inode: u64) -> bool {
        self.handles_by_inode.contains_key(&inode)
    }

    fn allocate_inode(&mut self) -> u64 {
        let ino = self.next_ino;
        self.next_ino += 1;
        ino
    }

    /// Use LOOKUP's identity check, reserving only a number for a new file.
    fn listed_inode(&mut self, path: PathBuf, dev: Option<u64>, entry: &HostDirent) -> u64 {
        let kind = match entry.d_type {
            libc::DT_UNKNOWN => None,
            libc::DT_REG => Some(FileKind::File),
            libc::DT_DIR => Some(FileKind::Dir),
            libc::DT_LNK => Some(FileKind::Symlink),
            _ => Some(FileKind::Other),
        };
        if let Some(dev) = dev
            && let Some(ino) = self.known_inode(&path, kind, (dev, entry.ino))
        {
            return ino;
        }
        if let Some(&ino) = self.listed[0].get(&path) {
            return ino;
        }
        let ino = self.listed[1]
            .remove(&path)
            .unwrap_or_else(|| self.allocate_inode());
        if self.listed[0].len() >= SESSION_LIMIT {
            self.listed.swap(0, 1);
            self.listed[0].clear();
        }
        self.listed[0].insert(path, ino);
        ino
    }

    /// The inode the guest already has for the file `host` of kind `kind`
    /// that the name `path` leads to now. A regular file is found by any of
    /// its links. A name the host gave to another file has no inode yet: the
    /// old one stays with the file the guest opened. Directories go by path
    /// alone, because the paths recorded below them do.
    fn known_inode(&self, path: &Path, kind: Option<FileKind>, host: (u64, u64)) -> Option<u64> {
        let at_path = self.by_path.get(path).copied();
        if matches!(kind, None | Some(FileKind::File))
            && let Some(&ino) = self.by_host.get(&host)
            && (at_path == Some(ino) || self.still_has(ino, host))
        {
            return Some(ino);
        }
        let ino = at_path?;
        let (old_kind, old_host) = match (self.inodes.get(&ino), self.idle.get(&ino)) {
            (Some(state), _) => (state.kind, state.host),
            (None, Some(idle)) => (idle.kind, idle.host),
            (None, None) => return None,
        };
        (kind.is_none_or(|k| k == old_kind)
            && (old_kind == FileKind::Dir || old_host.is_none_or(|old| old == host)))
        .then_some(ino)
    }

    /// Whether the inode `ino` of `by_host` is still the host file `host`.
    /// The descriptor of an open inode keeps the host from giving its number
    /// to another file. An idle one must be found by one of its paths.
    fn still_has(&self, ino: u64, host: (u64, u64)) -> bool {
        if let Some(state) = self.inodes.get(&ino) {
            return !state.dead;
        }
        let (Some(idle), Some(root)) = (self.idle.get(&ino), self.inodes.get(&ROOT_ID)) else {
            return false;
        };
        if self.by_path.get(&idle.path) != Some(&ino) {
            return false;
        }
        std::iter::once(&idle.path).chain(&idle.links).any(|path| {
            walk(&root.fd, path)
                .and_then(|(fd, ..)| fstat(fd.as_raw_fd()))
                .is_ok_and(|st| host_of(&st) == host)
        })
    }

    /// The inode for `path`, newly opened (`fd`) or already live: repeat
    /// lookups of one file, by any of its names, keep one guest inode. Bumps
    /// the lookup count.
    #[allow(clippy::too_many_arguments)]
    fn entry_for(
        &mut self,
        path: PathBuf,
        fd: OwnedFd,
        parent: OwnedFd,
        name: &[u8],
        kind: FileKind,
        st: &stat64,
    ) -> io::Result<Entry> {
        let host = host_of(st);
        let ino = match self.known_inode(&path, Some(kind), host) {
            Some(ino) if self.idle.contains_key(&ino) => {
                // An idle inode gets the descriptors of this lookup.
                let idle = self.idle.remove(&ino).expect("checked above");
                if let Err(e) = self.make_room(0) {
                    self.idle.insert(ino, idle);
                    return Err(e);
                }
                self.inodes.insert(
                    ino,
                    Inode {
                        fd,
                        parent,
                        name: name.to_vec(),
                        path: idle.path,
                        links: idle.links,
                        kind,
                        host: Some(host),
                        lookups: idle.lookups,
                        dead: false,
                        used: 0,
                    },
                );
                ino
            }
            Some(ino) => {
                // Refresh the descriptor: the old one may belong to a
                // directory the host replaced since the last lookup.
                if let Some(state) = self.inodes.get_mut(&ino) {
                    state.fd = fd;
                    state.parent = parent;
                    state.name = name.to_vec();
                    state.host = Some(host);
                    state.dead = false;
                }
                ino
            }
            None => {
                self.make_room(0)?;
                let ino = self
                    .listed
                    .iter_mut()
                    .find_map(|batch| batch.remove(&path))
                    .unwrap_or_else(|| self.allocate_inode());
                self.inodes.insert(
                    ino,
                    Inode {
                        fd,
                        parent,
                        name: name.to_vec(),
                        path: path.clone(),
                        links: Vec::new(),
                        kind,
                        host: Some(host),
                        lookups: 0,
                        dead: false,
                        used: 0,
                    },
                );
                ino
            }
        };
        if kind == FileKind::File {
            self.by_host.insert(host, ino);
        }
        self.add_name(ino, path.clone());
        self.lead_with(ino, &path);
        self.clock += 1;
        let state = self.inodes.get_mut(&ino).expect("just inserted");
        state.used = self.clock;
        state.lookups = state.lookups.saturating_add(1);
        let mut attr = *st;
        attr.st_ino = ino;
        Ok(Entry {
            inode: ino,
            generation: 0,
            attr,
            attr_flags: 0,
            attr_timeout: TIMEOUT,
            entry_timeout: TIMEOUT,
        })
    }

    /// Resolve one dirent of `dir` to a session inode (used by
    /// READDIRPLUS). `host_ino` is the inode number the directory lists.
    fn resolve(
        &mut self,
        path: &Path,
        dir: &OwnedFd,
        name: &[u8],
        host_ino: u64,
    ) -> io::Result<Entry> {
        // The descriptor at hand serves while the name still leads to its
        // file. An idle inode takes the descriptors opened below, as in
        // LOOKUP.
        if let Some(ino) = self.by_path.get(path)
            && let Some(state) = self.inodes.get(ino)
            && state.host.is_some_and(|(_, ino)| ino == host_ino)
        {
            let st = fstat(state.fd.as_raw_fd())?;
            let kind = state.kind;
            let fd = state.fd.try_clone()?;
            let parent = dir.try_clone()?;
            return self.entry_for(path.to_path_buf(), fd, parent, name, kind, &st);
        }
        let fd = openat(dir, name, libc::O_PATH | libc::O_NOFOLLOW)?;
        let st = fstat(fd.as_raw_fd())?;
        let parent = dir.try_clone()?;
        self.entry_for(
            path.to_path_buf(),
            fd,
            parent,
            name,
            kind_of(st.st_mode),
            &st,
        )
    }

    fn check_handle_capacity(&self) -> io::Result<()> {
        if self.handles.len() >= SESSION_LIMIT {
            return Err(io::Error::from_raw_os_error(libc::ENFILE));
        }
        Ok(())
    }

    fn insert_file_handle(
        &mut self,
        ino: u64,
        file: File,
        flags: i32,
        path: PathBuf,
    ) -> io::Result<u64> {
        self.check_handle_capacity()?;
        let handle = self.next_handle;
        self.next_handle += 1;
        self.handles.insert(
            handle,
            Handle {
                ino,
                kind: HandleKind::File {
                    file: Some(file),
                    flags,
                    path,
                },
            },
        );
        *self.handles_by_inode.entry(ino).or_default() += 1;
        Ok(handle)
    }

    fn open_file(&mut self, read_only: bool, inode: u64, flags: i32) -> io::Result<u64> {
        self.check_handle_capacity()?;
        self.wake(inode, 0)?;
        let state = live_inode(self, inode)?;
        if read_only
            && (flags & libc::O_ACCMODE != libc::O_RDONLY
                || flags & (libc::O_TRUNC | libc::O_APPEND | libc::O_CREAT) != 0)
        {
            return Err(io::Error::from_raw_os_error(libc::EROFS));
        }
        let host_flags = host_open_flags(flags);
        let file = open_for_guest(&state.fd, host_flags, self.writeback_cache)?;
        if flags & libc::O_TRUNC != 0 {
            file.set_len(0)?;
        }
        let path = state.path.clone();
        self.insert_file_handle(inode, file, host_flags, path)
    }

    /// The open file behind `handle`. No copy of its descriptor: to close one
    /// can wait for all writes to the file that are on the way.
    fn open_file_of(&self, inode: u64, handle: u64) -> io::Result<&File> {
        let open = self
            .handles
            .get(&handle)
            .ok_or_else(|| io::Error::from_raw_os_error(libc::EBADF))?;
        if open.ino != inode {
            return Err(io::Error::from_raw_os_error(libc::EBADF));
        }
        match &open.kind {
            HandleKind::File {
                file: Some(file), ..
            } => Ok(file),
            HandleKind::File { file: None, .. } => Err(io::Error::from_raw_os_error(libc::ESTALE)),
            HandleKind::Dir { .. } => Err(io::Error::from_raw_os_error(libc::EISDIR)),
        }
    }

    /// A copy of that file, which outlives the session lock.
    #[cfg(test)]
    fn file_handle(&self, inode: u64, handle: u64) -> io::Result<File> {
        self.open_file_of(inode, handle)?.try_clone()
    }

    /// READDIRPLUS under the session lock. `served` takes the inode of each
    /// entry `add_entry` accepted, in order: the caller undoes their lookups
    /// when the request fails.
    fn readdirplus(
        &mut self,
        inode: u64,
        handle: u64,
        size: u32,
        offset: u64,
        served: &mut Vec<u64>,
        add_entry: &mut dyn FnMut(DirEntry, Entry) -> io::Result<usize>,
    ) -> io::Result<()> {
        self.wake(inode, 0)?;
        let live = live_inode(self, inode)?;
        let dir_path = live.path.clone();
        let dir_fd = live.fd.try_clone()?;
        // Cookies are the host's own, as in `readdir`. A READDIRPLUS record
        // is several times its getdents64 record, so read a smaller batch:
        // what does not fit is read again by the next request.
        let mut used = 0usize;
        let mut position = offset;
        while used <= size as usize {
            let Some((entries, next)) =
                self.dir_batch(inode, handle, position, size as usize / 4)?
            else {
                break;
            };
            position = next;
            for cached in &entries {
                if used > size as usize {
                    return Ok(());
                }
                let path = dir_path.join(OsStr::from_bytes(&cached.name));
                // Resolve (or create) the session inode so the Entry carries
                // the server's own ino and a lookup count the kernel will
                // FORGET.
                let entry = match self.resolve(&path, &dir_fd, &cached.name, cached.ino) {
                    Ok(entry) => entry,
                    // The inode table is full. Skipping the entry would
                    // hide a file that exists, so say it: end a reply that
                    // already holds entries here (the guest asks again at
                    // the last cookie it took), and fail one that holds
                    // none.
                    Err(e) if e.raw_os_error() == Some(libc::ENFILE) => {
                        return if served.is_empty() { Err(e) } else { Ok(()) };
                    }
                    Err(_) => continue, // raced away; the guest re-lookups
                };
                let ino = entry.inode;
                match add_entry(
                    DirEntry {
                        ino,
                        offset: cached.cookie,
                        type_: cached.d_type as u32,
                        name: &cached.name,
                    },
                    entry,
                ) {
                    // The entry did not fit and the guest never sees it, so
                    // no FORGET comes for it: drop its lookup here.
                    Ok(0) => {
                        self.forget_one(ino, 1);
                        return Ok(());
                    }
                    Ok(len) => {
                        served.push(ino);
                        used += len;
                    }
                    Err(e) => {
                        self.forget_one(ino, 1);
                        return Err(e);
                    }
                }
            }
        }
        Ok(())
    }

    /// One bounded batch of the entries of `handle` after the cookie
    /// `offset`, with the cookie the stream then stands at. `None` is the
    /// end of the directory. A batch can be empty before the end (it held
    /// only `.` and `..`). Offset 0 rewinds, so the guest sees the
    /// directory as it is now.
    fn dir_batch(
        &mut self,
        inode: u64,
        handle: u64,
        offset: u64,
        budget: usize,
    ) -> io::Result<Option<(Vec<HostDirent>, u64)>> {
        let unopened = match self.handles.get(&handle) {
            Some(open) if open.ino != inode => {
                return Err(io::Error::from_raw_os_error(libc::EBADF));
            }
            Some(Handle {
                kind: HandleKind::Dir { dir, .. },
                ..
            }) => dir.is_none(),
            Some(_) => return Err(io::Error::from_raw_os_error(libc::ENOTDIR)),
            None => return Err(io::Error::from_raw_os_error(libc::EBADF)),
        };
        let opened = if unopened {
            self.wake(inode, 0)?;
            let fd = &live_inode(self, inode)?.fd;
            Some(reopen(fd, libc::O_RDONLY | libc::O_DIRECTORY)?)
        } else {
            None
        };
        let Some(Handle {
            kind: HandleKind::Dir { dir, position },
            ..
        }) = self.handles.get_mut(&handle)
        else {
            unreachable!("checked above, under the same lock");
        };
        if let Some(opened) = opened {
            *dir = Some(opened);
            *position = None;
        }
        let dir = dir.as_ref().expect("opened above");
        // Forget the position first: a failed seek or read leaves the
        // stream where nobody knows.
        if position.take() != Some(offset) {
            let target =
                i64::try_from(offset).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
            // SAFETY: lseek(2) on an owned fd; the return is the new offset.
            if unsafe { libc::lseek64(dir.as_raw_fd(), target, libc::SEEK_SET) } < 0 {
                return Err(io::Error::last_os_error());
            }
        }
        let Some((entries, last)) = read_dir_batch(dir, budget)? else {
            return Ok(None);
        };
        *position = Some(last);
        Ok(Some((entries, last)))
    }

    /// Directory entries the session keeps in memory between requests,
    /// over every open directory handle.
    #[cfg(test)]
    fn held_dirents(&self) -> usize {
        let cached = self.listed.iter().map(HashMap::len).sum::<usize>();
        let handles = self
            .handles
            .values()
            .map(|open| match &open.kind {
                // A directory handle is a descriptor and a cookie.
                HandleKind::Dir {
                    dir: _,
                    position: _,
                } => 0,
                HandleKind::File { .. } => 0,
            })
            .sum::<usize>();
        cached + handles
    }

    fn forget_handle(&mut self, inode: u64, handle: u64) {
        if self
            .handles
            .get(&handle)
            .is_some_and(|open| open.ino == inode)
        {
            self.handles.remove(&handle);
            if let Some(count) = self.handles_by_inode.get_mut(&inode) {
                *count -= 1;
                if *count == 0 {
                    self.handles_by_inode.remove(&inode);
                }
            }
            // The open kept the inode alive beyond its last FORGET.
            self.forget_one(inode, 0);
        }
    }
}

/// The live inode `ino`, or `ENOENT` for one the guest was never given or
/// one whose path died with a restore.
fn live_inode(session: &Session, ino: u64) -> io::Result<&Inode> {
    session
        .inodes
        .get(&ino)
        .filter(|inode| !inode.dead)
        .ok_or_else(|| io::Error::from_raw_os_error(libc::ENOENT))
}

/// A single path component from the guest, or the error the kernel expects.
fn checked_name(name: &CStr) -> io::Result<&[u8]> {
    let bytes = name.to_bytes();
    if bytes.is_empty()
        || bytes == b"."
        || bytes == b".."
        || bytes.contains(&b'/')
        || bytes.len() > 255
    {
        return Err(io::Error::from_raw_os_error(libc::EINVAL));
    }
    Ok(bytes)
}

/// The bytes of one normal path component, or `None` for anything else
/// (`..`, root, current dir).
fn normal_component<'a>(component: &std::path::Component<'a>) -> Option<&'a [u8]> {
    match component {
        std::path::Component::Normal(name) => Some(name.as_bytes()),
        _ => None,
    }
}

/// One `openat(2)` with `O_CLOEXEC`, owning the result.
fn openat(dir: &OwnedFd, name: &[u8], flags: i32) -> io::Result<OwnedFd> {
    let cname =
        CString::new(name.to_vec()).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
    // SAFETY: `cname` is NUL-terminated and outlives the call; the fd is
    // owned from return.
    let fd = unsafe { libc::openat(dir.as_raw_fd(), cname.as_ptr(), flags | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the fd is fresh and owned from the syscall above.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// `open(2)` on a whole path; only the share root, which the host named.
fn open_path(path: &Path, flags: i32) -> io::Result<OwnedFd> {
    let cname = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
    // SAFETY: `cname` is NUL-terminated; the fd is owned from return.
    let fd = unsafe { libc::open(cname.as_ptr(), flags | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the fd is fresh and owned from the syscall above.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn host_open_flags(flags: i32) -> i32 {
    // O_NOATIME depends on host ownership and O_DIRECT requires buffer
    // alignment the FUSE transport does not guarantee.
    // Append belongs to the individual FUSE WRITE.
    let allowed = libc::O_ACCMODE | libc::O_NONBLOCK | libc::O_SYNC | libc::O_DSYNC;
    (flags & allowed) | libc::O_CLOEXEC
}

/// `flags` with a write-only access mode made read-write when the writeback
/// cache is negotiated. The guest then fills a page before it writes part
/// of it, and sends that READ on the handle of the file being written, so
/// the host descriptor of a handle the guest opened `O_WRONLY` must read.
fn readable_flags(flags: i32, writeback_cache: bool) -> i32 {
    if writeback_cache && flags & libc::O_ACCMODE == libc::O_WRONLY {
        (flags & !libc::O_ACCMODE) | libc::O_RDWR
    } else {
        flags
    }
}

/// Open the file of a guest handle: [`reopen`] with [`readable_flags`]. A
/// file whose mode gives this process no read permission opens as the guest
/// asked, write-only, and a READ on that handle fails as it did before.
fn open_for_guest(path_fd: &OwnedFd, flags: i32, writeback_cache: bool) -> io::Result<File> {
    let readable = readable_flags(flags, writeback_cache);
    match reopen(path_fd, readable) {
        Err(e) if readable != flags && e.raw_os_error() == Some(libc::EACCES) => {
            reopen(path_fd, flags)
        }
        result => result,
    }
}

/// Walk `path` from `root` one component at a time, each opened `O_PATH`
/// and `O_NOFOLLOW` under the one before: the descriptor of the last
/// component, of its directory, and its name. A path is data (a snapshot,
/// or what a rename left recorded), so nothing but normal components is
/// walked and no symlink is followed.
fn walk(root: &OwnedFd, path: &Path) -> io::Result<(OwnedFd, OwnedFd, Vec<u8>)> {
    let mut fd = root.try_clone()?;
    let mut parent = root.try_clone()?;
    let mut name = Vec::new();
    for component in path.components() {
        let component = normal_component(&component)
            .ok_or_else(|| io::Error::from_raw_os_error(libc::EINVAL))?;
        let child = openat(&fd, component, libc::O_PATH | libc::O_NOFOLLOW)?;
        parent = fd;
        fd = child;
        name = component.to_vec();
    }
    Ok((fd, parent, name))
}

/// Run one creating syscall with no umask. The guest kernel applied the
/// guest's umask to the mode already (the server does not negotiate
/// `DONT_MASK`), so the umask this process was started with must not be
/// applied on top. The umask belongs to the process, which creates other
/// files on other threads, so the calling thread first takes a private copy
/// of its filesystem attributes (`unshare(CLONE_FS)`, once per thread) and
/// changes only that, for the length of the call. The server changes no
/// working directory or root, the other two things that copy holds. Where
/// the copy cannot be taken the umask is left alone.
fn without_umask<T>(create: impl FnOnce() -> T) -> T {
    thread_local! {
        static PRIVATE_FS: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    }
    let private = PRIVATE_FS.with(|private| {
        private.get().unwrap_or_else(|| {
            // SAFETY: unshare(2) with CLONE_FS takes no pointer and changes
            // only the calling thread.
            let taken = unsafe { libc::unshare(libc::CLONE_FS) } == 0;
            private.set(Some(taken));
            taken
        })
    });
    if !private {
        return create();
    }
    // SAFETY: umask(2) cannot fail; the mask is this thread's own here.
    let old = unsafe { libc::umask(0) };
    let out = create();
    // SAFETY: as above; this puts the thread's mask back.
    unsafe { libc::umask(old) };
    out
}

/// Reopen the inode held by an `O_PATH` descriptor through its procfs fd link.
fn reopen(path_fd: &OwnedFd, flags: i32) -> io::Result<File> {
    // Inspect the held inode, not its saved name or kind. This also
    // protects restored handles when a regular file became a special file.
    match kind_of(fstat(path_fd.as_raw_fd())?.st_mode) {
        FileKind::File => {}
        FileKind::Dir if flags & libc::O_DIRECTORY != 0 => {}
        FileKind::Symlink => return Err(io::Error::from_raw_os_error(libc::ELOOP)),
        _ => return Err(io::Error::from_raw_os_error(libc::EPERM)),
    }
    let path = CString::new(format!("/proc/self/fd/{}", path_fd.as_raw_fd()))
        .expect("proc path has no NUL");
    // SAFETY: `path` is NUL-terminated; the fd is owned from return.
    let fd = unsafe { libc::open(path.as_ptr(), flags | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the fd is fresh and owned from the open above.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn fstat(fd: RawFd) -> io::Result<stat64> {
    // SAFETY: stat64 is a POD struct; zeroing is its init.
    let mut st: stat64 = unsafe { std::mem::zeroed() };
    // SAFETY: `st` is an out-parameter of fstat(2); the fd is owned.
    if unsafe { libc::fstat64(fd, &mut st) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(st)
}

/// Which host file a stat describes, as (device, inode).
fn host_of(st: &stat64) -> (u64, u64) {
    (st.st_dev, st.st_ino)
}

/// Whether walking a path failed because the names no longer lead anywhere.
fn name_is_gone(e: &io::Error) -> bool {
    matches!(
        e.raw_os_error(),
        Some(libc::ENOENT | libc::ENOTDIR | libc::ELOOP | libc::EINVAL)
    )
}

fn kind_of(mode: libc::mode_t) -> FileKind {
    match mode & libc::S_IFMT {
        libc::S_IFDIR => FileKind::Dir,
        libc::S_IFLNK => FileKind::Symlink,
        libc::S_IFREG => FileKind::File,
        _ => FileKind::Other,
    }
}

fn symlinkat(target: &CStr, dir: &OwnedFd, name: &[u8]) -> io::Result<()> {
    let cname =
        CString::new(name.to_vec()).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
    // SAFETY: both strings are NUL-terminated; the fd is owned.
    if unsafe { libc::symlinkat(target.as_ptr(), dir.as_raw_fd(), cname.as_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn mknodat(dir: &OwnedFd, name: &[u8], mode: libc::mode_t, rdev: libc::dev_t) -> io::Result<()> {
    let cname =
        CString::new(name.to_vec()).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
    without_umask(|| {
        // SAFETY: `cname` is NUL-terminated; the fd is owned.
        if unsafe { libc::mknodat(dir.as_raw_fd(), cname.as_ptr(), mode, rdev) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    })
}

fn mkdirat(dir: &OwnedFd, name: &[u8], mode: libc::mode_t) -> io::Result<()> {
    let cname =
        CString::new(name.to_vec()).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
    without_umask(|| {
        // SAFETY: `cname` is NUL-terminated; the fd is owned.
        if unsafe { libc::mkdirat(dir.as_raw_fd(), cname.as_ptr(), mode) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    })
}

fn createat(dir: &OwnedFd, name: &[u8], flags: i32, mode: u32) -> io::Result<File> {
    let cname =
        CString::new(name.to_vec()).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
    let fd = without_umask(|| {
        // SAFETY: `cname` is NUL-terminated; the fd is owned from return.
        let fd = unsafe {
            libc::openat(
                dir.as_raw_fd(),
                cname.as_ptr(),
                flags | libc::O_CLOEXEC,
                mode as libc::mode_t,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(fd)
    })?;
    // SAFETY: the fd is fresh and owned from the open above.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn unlinkat(dir: &OwnedFd, name: &[u8], directory: bool) -> io::Result<()> {
    let cname =
        CString::new(name.to_vec()).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
    let flags = if directory { libc::AT_REMOVEDIR } else { 0 };
    // SAFETY: `cname` is NUL-terminated; the fd is owned.
    if unsafe { libc::unlinkat(dir.as_raw_fd(), cname.as_ptr(), flags) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Which host file `name` in `dir` is, as (device, inode); `None` when it
/// cannot be told.
fn host_identity(dir: &OwnedFd, name: &[u8]) -> Option<(u64, u64)> {
    let fd = openat(dir, name, libc::O_PATH | libc::O_NOFOLLOW).ok()?;
    fstat(fd.as_raw_fd()).ok().map(|st| host_of(&st))
}

fn renameat2(
    old_dir: &OwnedFd,
    old_name: &[u8],
    new_dir: &OwnedFd,
    new_name: &[u8],
    flags: u32,
) -> io::Result<()> {
    let old =
        CString::new(old_name.to_vec()).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
    let new =
        CString::new(new_name.to_vec()).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
    // SAFETY: both strings are NUL-terminated; both fds are owned.
    if unsafe {
        libc::renameat2(
            old_dir.as_raw_fd(),
            old.as_ptr(),
            new_dir.as_raw_fd(),
            new.as_ptr(),
            flags as libc::c_uint,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn linkat(path_fd: &OwnedFd, dir: &OwnedFd, name: &[u8]) -> io::Result<()> {
    let cname =
        CString::new(name.to_vec()).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
    // Older kernels require CAP_DAC_READ_SEARCH for AT_EMPTY_PATH. Follow
    // the procfs magic link to the held inode, even if its name changed.
    // If that inode is a symlink, its target stays unresolved.
    let source = CString::new(format!("/proc/self/fd/{}", path_fd.as_raw_fd())).unwrap();
    // SAFETY: both strings are NUL-terminated and both fds stay live.
    if unsafe {
        libc::linkat(
            libc::AT_FDCWD,
            source.as_ptr(),
            dir.as_raw_fd(),
            cname.as_ptr(),
            libc::AT_SYMLINK_FOLLOW,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Change the held inode, never a saved name that may have been replaced.
fn fchmodat(fd: &OwnedFd, mode: libc::mode_t) -> io::Result<()> {
    match kind_of(fstat(fd.as_raw_fd())?.st_mode) {
        FileKind::File | FileKind::Dir => {}
        FileKind::Symlink => return Err(io::Error::from_raw_os_error(libc::ELOOP)),
        FileKind::Other => return Err(io::Error::from_raw_os_error(libc::EPERM)),
    }
    // Unlike opening for read, chmod through the held fd also works for
    // an owner restoring permissions on a mode-000 file. Never allow a
    // symlink here: chmod would follow its target.
    let path = CString::new(format!("/proc/self/fd/{}", fd.as_raw_fd())).unwrap();
    // SAFETY: the path is NUL-terminated and the owned fd remains live.
    if unsafe { libc::chmod(path.as_ptr(), mode) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// A NUL-terminated copy of one component.
fn cname(name: &[u8]) -> CString {
    CString::new(name.to_vec()).expect("a component has no NUL")
}

fn fchownat(fd: &OwnedFd, valid: SetattrValid, attr: &stat64) -> io::Result<()> {
    // -1 leaves a field unchanged; uid_t and gid_t are unsigned on Linux.
    let uid = if valid.contains(SetattrValid::UID) {
        attr.st_uid
    } else {
        u32::MAX
    };
    let gid = if valid.contains(SetattrValid::GID) {
        attr.st_gid
    } else {
        u32::MAX
    };
    // SAFETY: the empty path names the owned O_PATH fd, including symlinks.
    if unsafe {
        libc::fchownat(
            fd.as_raw_fd(),
            c"".as_ptr(),
            uid,
            gid,
            libc::AT_EMPTY_PATH | libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Truncate through a write-mode reopen: O_PATH handles cannot carry
/// ftruncate(2).
fn truncateat(fd: &OwnedFd, size: i64) -> io::Result<()> {
    if kind_of(fstat(fd.as_raw_fd())?.st_mode) != FileKind::File {
        return Err(io::Error::from_raw_os_error(libc::EINVAL));
    }
    ftruncate(&reopen(fd, libc::O_WRONLY)?, size)
}

fn ftruncate(file: &File, size: i64) -> io::Result<()> {
    // SAFETY: the fd is owned for the call.
    if unsafe { libc::ftruncate(file.as_raw_fd(), size) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// What the link behind this descriptor says, on a mount that hides it from
/// `readlink`: the files of a vmlab client on its server. There the host must
/// follow no link, and this process follows none. The guest gets the text and
/// follows it in its own tree. `src/client_paths.rs` has the other end.
fn hidden_target(link: &OwnedFd) -> Option<Vec<u8>> {
    let path = CString::new(format!("/proc/self/fd/{}", link.as_raw_fd())).ok()?;
    let mut target = vec![0u8; libc::PATH_MAX as usize];
    // SAFETY: both names are NUL-terminated and `target` is writable for its
    // length. The path leads to the link itself and not to its target.
    let n = unsafe {
        libc::getxattr(
            path.as_ptr(),
            c"system.vmlab_link".as_ptr(),
            target.as_mut_ptr().cast(),
            target.len(),
        )
    };
    target.truncate(usize::try_from(n).ok()?);
    Some(target)
}

/// `close(2)` on a copy of the descriptor, for the error that it reports.
fn close_a_copy(file: &File) -> io::Result<()> {
    use std::os::fd::IntoRawFd as _;

    let copy = file.try_clone()?.into_raw_fd();
    // SAFETY: the copy is owned here, and nothing uses it after this.
    if unsafe { libc::close(copy) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The descriptor has `O_APPEND` while this value lives. A FUSE file system
/// learns that a write is an append only from this flag, and not from
/// `RWF_APPEND`. The session lock keeps every other write away from it.
struct Appending<'a> {
    file: &'a File,
    flags: i32,
}

impl<'a> Appending<'a> {
    fn on(file: &'a File) -> io::Result<Self> {
        // SAFETY: F_GETFL reads the flags of an open descriptor.
        let flags = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) };
        if flags < 0 {
            return Err(io::Error::last_os_error());
        }
        let appending = flags | libc::O_APPEND;
        // SAFETY: F_SETFL sets the flags of the same open descriptor.
        if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETFL, appending) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { file, flags })
    }
}

impl Drop for Appending<'_> {
    fn drop(&mut self) {
        // SAFETY: F_SETFL sets the flags of the open descriptor back.
        unsafe { libc::fcntl(self.file.as_raw_fd(), libc::F_SETFL, self.flags) };
    }
}

/// Whether the descriptor itself allows writing, as the host sees it.
fn opened_for_writing(file: &File) -> bool {
    // SAFETY: F_GETFL reads the flags of an owned descriptor.
    let flags = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) };
    flags >= 0 && matches!(flags & libc::O_ACCMODE, libc::O_WRONLY | libc::O_RDWR)
}

fn utimensat(fd: &OwnedFd, valid: SetattrValid, attr: &stat64) -> io::Result<()> {
    let omit = libc::UTIME_OMIT;
    let times = [
        if valid.contains(SetattrValid::ATIME) {
            libc::timespec {
                tv_sec: attr.st_atime,
                tv_nsec: attr.st_atime_nsec,
            }
        } else {
            libc::timespec {
                tv_sec: 0,
                tv_nsec: omit,
            }
        },
        if valid.contains(SetattrValid::MTIME) {
            libc::timespec {
                tv_sec: attr.st_mtime,
                tv_nsec: attr.st_mtime_nsec,
            }
        } else {
            libc::timespec {
                tv_sec: 0,
                tv_nsec: omit,
            }
        },
    ];
    // SAFETY: the empty path names the owned O_PATH fd and times outlives the call.
    if unsafe {
        libc::utimensat(
            fd.as_raw_fd(),
            c"".as_ptr(),
            times.as_ptr(),
            libc::AT_EMPTY_PATH | libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn fsync(fd: RawFd, datasync: bool) -> io::Result<()> {
    // SAFETY: the fd is owned.
    if unsafe {
        if datasync {
            libc::fdatasync(fd)
        } else {
            libc::fsync(fd)
        }
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Read one batch of a directory stream with a single getdents64 of at
/// most `budget` bytes (kept within `DIR_BATCH_MIN..=DIR_BATCH_MAX`),
/// skipping `.` and `..` (the guest VFS synthesises them). Returns the
/// entries and the cookie of the last record read, or `None` at the end.
fn read_dir_batch(dir: &File, budget: usize) -> io::Result<Option<(Vec<HostDirent>, u64)>> {
    let mut buffer = vec![0u8; budget.clamp(DIR_BATCH_MIN, DIR_BATCH_MAX)];
    // SAFETY: `buffer` is writable for its length; the fd is owned.
    let n = unsafe {
        libc::syscall(
            libc::SYS_getdents64,
            dir.as_raw_fd(),
            buffer.as_mut_ptr(),
            buffer.len(),
        )
    };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    if n == 0 {
        return Ok(None);
    }
    let mut entries = Vec::new();
    let mut last = 0u64;
    let mut pos = 0usize;
    while pos < n as usize {
        if pos + DIRENT_FIXED > n as usize {
            return Err(io::Error::from_raw_os_error(libc::EIO));
        }
        // Parse bytes rather than forming an aligned reference into a u8 buffer.
        let record = &buffer[pos..n as usize];
        let ino = u64::from_ne_bytes(record[..8].try_into().unwrap());
        // `d_off` is signed on the host and never negative.
        let cookie = u64::from_ne_bytes(record[8..16].try_into().unwrap());
        let reclen = u16::from_ne_bytes(record[16..18].try_into().unwrap()) as usize;
        if reclen < DIRENT_FIXED || pos + reclen > n as usize {
            return Err(io::Error::from_raw_os_error(libc::EIO));
        }
        let name = buffer[pos + DIRENT_FIXED..pos + reclen]
            .iter()
            .copied()
            .take_while(|b| *b != 0)
            .collect::<Vec<u8>>();
        if name != b"." && name != b".." {
            entries.push(HostDirent {
                ino,
                name,
                d_type: record[18],
                cookie,
            });
        }
        last = cookie;
        pos += reclen;
    }
    Ok(Some((entries, last)))
}

/// offsetof(d_type) in `struct linux_dirent64`: 8 + 8 + 2 + 1.
const DIRENT_FIXED: usize = 19;

#[cfg(test)]
pub(super) mod tests {
    use crate::virtio::fs::fuse::file_buf::FileVolatileSlice;
    use std::ffi::CString;
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn ctx() -> Context {
        Context::new()
    }

    fn name(bytes: &[u8]) -> CString {
        CString::new(bytes.to_vec()).unwrap()
    }

    /// A writable share over a scratch directory.
    fn scratch() -> (tempfile::TempDir, PassthroughFs) {
        let dir = tempfile::tempdir().unwrap();
        let fs = PassthroughFs::new(dir.path().to_path_buf(), false).unwrap();
        std::fs::write(dir.path().join("hello.txt"), b"hello share\n").unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub/nested.txt"), b"nested\n").unwrap();
        std::os::unix::fs::symlink("hello.txt", dir.path().join("link")).unwrap();
        (dir, fs)
    }

    /// A share over `dir` as a snapshot restores it whose guest negotiated
    /// the writeback cache, which the server no longer offers.
    fn restored_writeback(dir: &tempfile::TempDir) -> PassthroughFs {
        let fs = PassthroughFs::new(dir.path().to_path_buf(), false).unwrap();
        let mut state = fs.save_state();
        assert_eq!(state[4..6], [2, 0], "version 2, no writeback cache");
        state[5] = 1;
        fs.restore_state(&state).unwrap();
        assert!(fs.inner.lock().writeback_cache);
        fs
    }

    /// LOOKUP one name under the root.
    fn lookup(fs: &PassthroughFs, bytes: &[u8]) -> io::Result<Entry> {
        FileSystem::lookup(fs, &ctx(), ROOT_ID, &name(bytes))
    }

    #[test]
    fn lookup_serves_children_with_server_inodes() {
        let (_dir, fs) = scratch();
        let entry = lookup(&fs, b"hello.txt").unwrap();
        assert!(entry.inode != ROOT_ID);
        // The server's inode number is what the guest sees in stat.
        assert_eq!(entry.attr.st_ino, entry.inode);
        assert!(entry.attr.st_mode & libc::S_IFMT == libc::S_IFREG);
        // Repeat lookups of one path share one inode.
        assert_eq!(lookup(&fs, b"hello.txt").unwrap().inode, entry.inode);
    }

    #[test]
    fn hostile_create_symlink_cannot_truncate_outside_share() {
        let (dir, fs) = scratch();
        let outside = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(outside.path(), b"private").unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("escape")).unwrap();
        let result = fs.create(
            &ctx(),
            ROOT_ID,
            c"escape",
            CreateIn {
                flags: (libc::O_RDWR | libc::O_TRUNC) as u32,
                mode: 0o600,
                ..Default::default()
            },
        );
        assert_eq!(std::fs::read(outside.path()).unwrap(), b"private");
        assert_eq!(result.unwrap_err().raw_os_error(), Some(libc::ELOOP));
    }

    #[test]
    fn hostile_readonly_open_refuses_mutating_flags() {
        let (dir, _) = scratch();
        let fs = PassthroughFs::new(dir.path().to_path_buf(), true).unwrap();
        let ino = lookup(&fs, b"hello.txt").unwrap().inode;
        for flags in [libc::O_TRUNC, libc::O_APPEND, libc::O_CREAT] {
            let result = fs.open(&ctx(), ino, flags as u32, 0);
            assert_eq!(
                std::fs::read(dir.path().join("hello.txt")).unwrap(),
                b"hello share\n"
            );
            assert_eq!(result.unwrap_err().raw_os_error(), Some(libc::EROFS));
        }
    }

    #[test]
    fn hostile_setattr_swapped_name_changes_only_original_inode() {
        let (dir, fs) = scratch();
        let entry = lookup(&fs, b"hello.txt").unwrap();
        let outside = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(outside.path(), b"private").unwrap();
        std::fs::rename(dir.path().join("hello.txt"), dir.path().join("original")).unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("hello.txt")).unwrap();
        let mut attr = entry.attr;
        attr.st_size = 2;
        attr.st_mode = 0o640;
        fs.setattr(
            &ctx(),
            entry.inode,
            attr,
            None,
            SetattrValid::SIZE | SetattrValid::MODE,
        )
        .unwrap();
        assert_eq!(std::fs::read(outside.path()).unwrap(), b"private");
        assert_eq!(std::fs::read(dir.path().join("original")).unwrap(), b"he");
    }

    #[test]
    fn hostile_mknod_refuses_fifo_and_devices() {
        let (_dir, fs) = scratch();
        for mode in [libc::S_IFIFO, libc::S_IFCHR, libc::S_IFBLK] {
            assert_eq!(
                fs.mknod(&ctx(), ROOT_ID, c"special", mode | 0o600, 0, 0)
                    .unwrap_err()
                    .raw_os_error(),
                Some(libc::EPERM)
            );
        }
    }

    #[test]
    fn hostile_fifo_open_is_refused_even_with_nonblock() {
        let (dir, fs) = scratch();
        let root = open_path(dir.path(), libc::O_PATH).unwrap();
        mknodat(&root, b"fifo", libc::S_IFIFO | 0o600, 0).unwrap();
        let ino = lookup(&fs, b"fifo").unwrap().inode;
        // NONBLOCK keeps the pre-fix regression safe to run.
        assert_eq!(
            fs.open(&ctx(), ino, libc::O_NONBLOCK as u32, 0)
                .unwrap_err()
                .raw_os_error(),
            Some(libc::EPERM)
        );
    }

    #[test]
    fn hostile_inode_lookup_flood_is_bounded() {
        let (dir, fs) = scratch();
        // The root is one of the inodes. Past the open and the idle table
        // together the guest is refused, and descriptors stay within the
        // open table all the way.
        let room = SESSION_LIMIT + IDLE_LIMIT - 1;
        for i in 0..room + 4 {
            let n = format!("inode-{i}");
            std::fs::write(dir.path().join(&n), b"").unwrap();
            let result = lookup(&fs, n.as_bytes());
            if i >= room {
                assert_eq!(result.unwrap_err().raw_os_error(), Some(libc::ENFILE));
            } else {
                result.unwrap();
            }
            let session = fs.inner.lock();
            assert!(session.inodes.len() <= SESSION_LIMIT);
            assert!(session.idle.len() <= IDLE_LIMIT);
        }
        // FORGET gives the room back.
        let ino = lookup(&fs, b"inode-0").unwrap().inode;
        FileSystem::forget(&fs, &ctx(), ino, 2);
        lookup(&fs, format!("inode-{room}").as_bytes()).unwrap();
    }

    /// Look up `count` new files so that every inode looked up before them
    /// that can go idle does, then FORGET the new ones.
    fn crowd_out(dir: &tempfile::TempDir, fs: &PassthroughFs, tag: &str, count: usize) {
        let mut inodes = Vec::new();
        for n in 0..count {
            let file = format!("{tag}{n:02}");
            std::fs::write(dir.path().join(&file), []).unwrap();
            inodes.push(lookup(fs, file.as_bytes()).unwrap().inode);
        }
        for ino in inodes {
            FileSystem::forget(fs, &ctx(), ino, 1);
        }
    }

    #[test]
    fn idle_inode_cannot_reclaim_a_name_after_unlink() {
        let (dir, fs) = scratch();
        let path = dir.path().join("hello.txt");
        let other = dir.path().join("other");
        std::fs::hard_link(&path, &other).unwrap();
        let old = lookup(&fs, b"hello.txt").unwrap().inode;
        crowd_out(&dir, &fs, "a", SESSION_LIMIT);
        assert!(fs.inner.lock().idle.contains_key(&old));
        fs.unlink(&ctx(), ROOT_ID, &name(b"hello.txt")).unwrap();

        // The host restores the same file at the old name without a lookup.
        std::fs::hard_link(&other, &path).unwrap();
        let new = lookup(&fs, b"other").unwrap().inode;
        assert_ne!(new, old);
        assert_eq!(lookup(&fs, b"hello.txt").unwrap().inode, new);
    }

    #[test]
    fn an_idle_inode_follows_its_file_and_no_other() {
        let (dir, fs) = scratch();
        let hello = lookup(&fs, b"hello.txt").unwrap().inode;
        let sub = lookup(&fs, b"sub").unwrap().inode;
        let nested = FileSystem::lookup(&fs, &ctx(), sub, &name(b"nested.txt"))
            .unwrap()
            .inode;
        let link = lookup(&fs, b"link").unwrap().inode;
        crowd_out(&dir, &fs, "a", SESSION_LIMIT);
        {
            let session = fs.inner.lock();
            for ino in [hello, sub, nested, link] {
                assert!(session.idle.contains_key(&ino), "inode {ino} is idle");
            }
        }
        // A rename of the directory carries the idle inodes below it.
        FileSystem::rename(
            &fs,
            &ctx(),
            ROOT_ID,
            &name(b"sub"),
            ROOT_ID,
            &name(b"moved"),
            0,
        )
        .unwrap();
        crowd_out(&dir, &fs, "b", SESSION_LIMIT);
        assert_eq!(read_all(&fs, nested), b"nested\n");
        assert_eq!(lookup(&fs, b"moved").unwrap().inode, sub);
        assert_eq!(
            FileSystem::readlink(&fs, &ctx(), link).unwrap(),
            b"hello.txt"
        );

        // The host puts another file at the name: the idle inode is not
        // that file, and a lookup of the name gives the file there now a
        // node id of its own.
        crowd_out(&dir, &fs, "c", SESSION_LIMIT);
        assert!(fs.inner.lock().idle.contains_key(&hello));
        std::fs::write(dir.path().join("other"), b"another file").unwrap();
        std::fs::rename(dir.path().join("other"), dir.path().join("hello.txt")).unwrap();
        assert_eq!(
            FileSystem::getattr(&fs, &ctx(), hello, None)
                .unwrap_err()
                .raw_os_error(),
            Some(libc::ESTALE)
        );
        let other = lookup(&fs, b"hello.txt").unwrap().inode;
        assert_ne!(other, hello);
        assert_eq!(read_all(&fs, other), b"another file");
    }

    #[test]
    fn init_leaves_lengths_and_mtimes_to_the_host() {
        let (dir, fs) = scratch();
        for read_only in [false, true] {
            let fs = PassthroughFs::new(dir.path().to_path_buf(), read_only).unwrap();
            let enabled = fs.init(FsOptions::all()).unwrap();
            // A guest with the writeback cache ignores both.
            assert!(!enabled.contains(FsOptions::WRITEBACK_CACHE));
            assert!(enabled.contains(FsOptions::AUTO_INVAL_DATA));
        }
        // Attributes and names are asked for again after a second.
        let entry = lookup(&fs, b"hello.txt").unwrap();
        let (_, attr_timeout) = FileSystem::getattr(&fs, &ctx(), entry.inode, None).unwrap();
        for timeout in [entry.attr_timeout, entry.entry_timeout, attr_timeout] {
            assert!(timeout <= Duration::from_secs(1));
        }
    }

    #[test]
    fn host_changes_reach_both_hard_links_and_an_open_handle() {
        let (dir, fs) = scratch();
        fs.init(FsOptions::all()).unwrap();
        let path = dir.path().join("hello.txt");
        std::fs::hard_link(&path, dir.path().join("twin")).unwrap();
        let ino = lookup(&fs, b"hello.txt").unwrap().inode;
        assert_eq!(lookup(&fs, b"twin").unwrap().inode, ino);
        let (handle, _, _) = FileSystem::open(&fs, &ctx(), ino, libc::O_RDONLY as u32, 0).unwrap();
        let mut last = read_all(&fs, ino);
        for content in [&b"hello share\nand more\n"[..], b"short\n", b"SHORT\n"] {
            assert_ne!(last, content);
            std::fs::write(&path, content).unwrap();
            for name in [&b"hello.txt"[..], b"twin"] {
                let entry = lookup(&fs, name).unwrap();
                assert_eq!(entry.inode, ino);
                assert_eq!(entry.attr.st_size, content.len() as i64);
            }
            for handle in [None, handle] {
                let (st, _) = FileSystem::getattr(&fs, &ctx(), ino, handle).unwrap();
                assert_eq!(st.st_size, content.len() as i64);
            }
            last = read_all(&fs, ino);
            assert_eq!(last, content);
        }
    }

    #[test]
    fn every_way_to_a_hard_link_gives_the_same_node() {
        let (dir, fs) = scratch();
        let hello = lookup(&fs, b"hello.txt").unwrap().inode;
        let made = FileSystem::link(&fs, &ctx(), hello, ROOT_ID, &name(b"made")).unwrap();
        assert_eq!(made.inode, hello);
        assert_eq!(made.attr.st_nlink, 2);
        std::fs::hard_link(dir.path().join("made"), dir.path().join("sub/deep")).unwrap();
        let sub = lookup(&fs, b"sub").unwrap().inode;
        let handle = fs.opendir(&ctx(), sub, 0).unwrap().0.unwrap();
        let mut listed = HashMap::new();
        fs.readdir(&ctx(), sub, handle, 4096, 0, &mut |d| {
            listed.insert(d.name.to_vec(), d.ino);
            Ok(d.name.len() + 24)
        })
        .unwrap();
        assert_eq!(listed[&b"deep"[..]], hello);
        let mut plus = HashMap::new();
        FileSystem::readdirplus(&fs, &ctx(), sub, handle, 4096, 0, &mut |d, entry| {
            plus.insert(d.name.to_vec(), entry.inode);
            Ok(d.name.len() + 152)
        })
        .unwrap();
        assert_eq!(plus[&b"deep"[..]], hello);
        assert_ne!(plus[&b"nested.txt"[..]], hello);
        let mut open = create_in();
        open.flags = libc::O_RDONLY as u32;
        let (entry, ..) = FileSystem::create(&fs, &ctx(), ROOT_ID, &name(b"made"), open).unwrap();
        assert_eq!(entry.inode, hello);
    }

    #[test]
    fn a_hard_linked_node_lives_on_under_its_other_names() {
        let (dir, fs) = scratch();
        let hello = lookup(&fs, b"hello.txt").unwrap().inode;
        for link in [&b"twin"[..], b"third"] {
            FileSystem::link(&fs, &ctx(), hello, ROOT_ID, &name(link)).unwrap();
        }
        FileSystem::unlink(&fs, &ctx(), ROOT_ID, &name(b"hello.txt")).unwrap();
        // Idle and found again by a name that is left, although the host
        // removed the other one.
        crowd_out(&dir, &fs, "a", SESSION_LIMIT);
        assert!(fs.inner.lock().idle.contains_key(&hello));
        std::fs::remove_file(dir.path().join("twin")).unwrap();
        assert_eq!(read_all(&fs, hello), b"hello share\n");
        // A new link the host makes leads to the idle node as well.
        crowd_out(&dir, &fs, "b", 2 * SESSION_LIMIT);
        std::fs::hard_link(dir.path().join("third"), dir.path().join("fourth")).unwrap();
        assert_eq!(lookup(&fs, b"fourth").unwrap().inode, hello);

        // A rename moves the one name and leaves the other.
        FileSystem::rename(
            &fs,
            &ctx(),
            ROOT_ID,
            &name(b"fourth"),
            ROOT_ID,
            &name(b"fifth"),
            0,
        )
        .unwrap();
        assert_eq!(lookup(&fs, b"third").unwrap().inode, hello);
        assert_eq!(lookup(&fs, b"fifth").unwrap().inode, hello);

        // The snapshot keeps one path; the other link finds the node again.
        let restored = PassthroughFs::new(dir.path().to_path_buf(), false).unwrap();
        restored.restore_state(&fs.save_state()).unwrap();
        assert_eq!(lookup(&restored, b"third").unwrap().inode, hello);
        assert_eq!(lookup(&restored, b"fifth").unwrap().inode, hello);
    }

    #[test]
    fn a_name_the_host_gave_to_another_file_gets_another_node() {
        let (dir, fs) = scratch();
        let path = dir.path().join("hello.txt");
        std::fs::hard_link(&path, dir.path().join("twin")).unwrap();
        let old = lookup(&fs, b"hello.txt").unwrap().inode;
        assert_eq!(lookup(&fs, b"twin").unwrap().inode, old);
        let (handle, _, _) = FileSystem::open(&fs, &ctx(), old, libc::O_RDONLY as u32, 0).unwrap();
        std::fs::write(dir.path().join("new"), b"new").unwrap();
        std::fs::rename(dir.path().join("new"), &path).unwrap();

        // Also through a listing, which reads no name by itself.
        let dir_handle = fs.opendir(&ctx(), ROOT_ID, 0).unwrap().0.unwrap();
        let mut sizes = HashMap::new();
        FileSystem::readdirplus(
            &fs,
            &ctx(),
            ROOT_ID,
            dir_handle,
            4096,
            0,
            &mut |d, entry| {
                sizes.insert(d.name.to_vec(), (entry.inode, entry.attr.st_size));
                Ok(d.name.len() + 152)
            },
        )
        .unwrap();
        assert_eq!(sizes[&b"twin"[..]], (old, 12));
        let (new, size) = sizes[&b"hello.txt"[..]];
        assert_ne!(new, old);
        assert_eq!(size, 3);
        assert_eq!(lookup(&fs, b"hello.txt").unwrap().inode, new);
        assert_eq!(read_all(&fs, new), b"new");
        // The open handle and the other link stay with the old file.
        let (st, _) = FileSystem::getattr(&fs, &ctx(), old, handle).unwrap();
        assert_eq!(st.st_size, 12);
        assert_eq!(read_all(&fs, old), b"hello share\n");
    }

    #[test]
    fn hostile_link_flood_is_bounded_and_forgotten_whole() {
        let (_dir, fs) = scratch();
        let hello = lookup(&fs, b"hello.txt").unwrap().inode;
        let count = 3 * LINK_LIMIT;
        for n in 0..count {
            let link = format!("l{n:02}");
            let entry = FileSystem::link(&fs, &ctx(), hello, ROOT_ID, &name(link.as_bytes()));
            assert_eq!(entry.unwrap().inode, hello);
        }
        // The root, the first name and the remembered links.
        assert_eq!(fs.inner.lock().by_path.len(), 2 + LINK_LIMIT);
        assert_eq!(lookup(&fs, b"l00").unwrap().inode, hello);
        FileSystem::forget(&fs, &ctx(), hello, count as u64 + 2);
        let session = fs.inner.lock();
        assert!(!session.inodes.contains_key(&hello));
        assert_eq!(session.by_path.len(), 1);
        assert!(session.by_host.is_empty());
    }

    #[test]
    fn an_idle_inode_that_lost_its_name_is_stale() {
        let (dir, fs) = scratch();
        let hello = lookup(&fs, b"hello.txt").unwrap().inode;
        crowd_out(&dir, &fs, "a", SESSION_LIMIT);
        assert!(fs.inner.lock().idle.contains_key(&hello));
        FileSystem::unlink(&fs, &ctx(), ROOT_ID, &name(b"hello.txt")).unwrap();
        // Whatever is created at the name is another file with another
        // node id; the removed inode does not come back as it.
        let (made, _, _, _) =
            FileSystem::create(&fs, &ctx(), ROOT_ID, &name(b"hello.txt"), create_in()).unwrap();
        assert_ne!(made.inode, hello);
        assert_eq!(
            FileSystem::getattr(&fs, &ctx(), hello, None)
                .unwrap_err()
                .raw_os_error(),
            Some(libc::ESTALE)
        );
        // FORGET drops it and leaves the name with its new owner.
        FileSystem::forget(&fs, &ctx(), hello, 1);
        assert!(!fs.inner.lock().idle.contains_key(&hello));
        assert_eq!(lookup(&fs, b"hello.txt").unwrap().inode, made.inode);
    }

    #[test]
    fn an_inode_with_a_handle_or_without_a_name_keeps_its_descriptor() {
        let (dir, fs) = scratch();
        let hello = lookup(&fs, b"hello.txt").unwrap().inode;
        let (handle, _, _) =
            FileSystem::open(&fs, &ctx(), hello, libc::O_RDONLY as u32, 0).unwrap();
        // Removed on the host side of the guest's view: only the
        // descriptor still reaches this file.
        let sub = lookup(&fs, b"sub").unwrap().inode;
        let nested = FileSystem::lookup(&fs, &ctx(), sub, &name(b"nested.txt"))
            .unwrap()
            .inode;
        FileSystem::unlink(&fs, &ctx(), sub, &name(b"nested.txt")).unwrap();
        crowd_out(&dir, &fs, "a", 2 * SESSION_LIMIT);
        {
            let session = fs.inner.lock();
            assert!(session.inodes.contains_key(&hello));
            assert!(session.inodes.contains_key(&nested));
            assert!(session.inodes.len() <= SESSION_LIMIT);
        }
        let (st, _) = FileSystem::getattr(&fs, &ctx(), nested, None).unwrap();
        assert_eq!(st.st_nlink, 0);
        // Released, the inode can go idle like any other.
        FileSystem::release(&fs, &ctx(), hello, 0, handle.unwrap(), false, false, None).unwrap();
        crowd_out(&dir, &fs, "b", SESSION_LIMIT);
        assert!(fs.inner.lock().idle.contains_key(&hello));
        assert_eq!(read_all(&fs, hello), b"hello share\n");
    }

    #[test]
    fn a_session_with_idle_inodes_round_trips() {
        let (dir, fs) = scratch();
        let hello = lookup(&fs, b"hello.txt").unwrap().inode;
        for n in 0..SESSION_LIMIT {
            let file = format!("a{n:02}");
            std::fs::write(dir.path().join(&file), []).unwrap();
            lookup(&fs, file.as_bytes()).unwrap();
        }
        // Opened last, so its inode is saved after a full table of others.
        let last = format!("a{:02}", SESSION_LIMIT - 1);
        let held = lookup(&fs, last.as_bytes()).unwrap().inode;
        std::fs::write(dir.path().join(&last), b"held").unwrap();
        let (handle, _, _) = FileSystem::open(&fs, &ctx(), held, libc::O_RDONLY as u32, 0).unwrap();
        assert!(fs.inner.lock().idle.contains_key(&hello));
        let state = fs.save_state();

        let restored = PassthroughFs::new(dir.path().to_path_buf(), false).unwrap();
        restored.restore_state(&state).unwrap();
        // The same inodes and handles, whichever of them hold descriptors.
        assert_eq!(restored.save_state(), state);
        {
            let session = restored.inner.lock();
            assert!(session.inodes.len() <= SESSION_LIMIT);
            assert_eq!(
                session.inodes.len() + session.idle.len(),
                SESSION_LIMIT + 2,
                "the root, hello.txt and the files"
            );
            assert!(session.inodes.contains_key(&held));
        }
        let mut served = Vec::new();
        let n = FileSystem::read(
            &restored,
            &ctx(),
            held,
            handle.unwrap(),
            &mut SinkWriter(&mut served),
            64,
            0,
            None,
            0,
        )
        .unwrap();
        assert_eq!(&served[..n], b"held");
        assert_eq!(read_all(&restored, hello), b"hello share\n");
        assert_eq!(lookup(&restored, b"hello.txt").unwrap().inode, hello);
    }

    #[test]
    fn hostile_handle_open_flood_is_bounded() {
        let (_dir, fs) = scratch();
        let ino = lookup(&fs, b"hello.txt").unwrap().inode;
        for _ in 0..32 {
            fs.open(&ctx(), ino, 0, 0).unwrap();
        }
        assert_eq!(
            fs.open(&ctx(), ino, 0, 0).unwrap_err().raw_os_error(),
            Some(libc::ENFILE)
        );
        assert_eq!(
            fs.opendir(&ctx(), ROOT_ID, 0).unwrap_err().raw_os_error(),
            Some(libc::ENFILE)
        );
    }

    #[test]
    fn hostile_symlink_setattr_size_is_refused() {
        let (dir, fs) = scratch();
        let entry = lookup(&fs, b"link").unwrap();
        let mut attr = entry.attr;
        attr.st_size = 0;
        let result = fs.setattr(&ctx(), entry.inode, attr, None, SetattrValid::SIZE);
        assert_eq!(
            std::fs::read(dir.path().join("hello.txt")).unwrap(),
            b"hello share\n"
        );
        assert_eq!(result.unwrap_err().raw_os_error(), Some(libc::EINVAL));
    }

    #[test]
    fn hostile_open_flags_cannot_turn_data_handle_into_path_handle() {
        let (_dir, fs) = scratch();
        let ino = lookup(&fs, b"hello.txt").unwrap().inode;
        let (handle, _, _) = fs.open(&ctx(), ino, libc::O_PATH as u32, 0).unwrap();
        let file = fs.inner.lock().file_handle(ino, handle.unwrap()).unwrap();
        use std::os::unix::fs::FileExt;
        let mut data = [0; 5];
        file.read_exact_at(&mut data, 0).unwrap();
        assert_eq!(&data, b"hello");
    }

    #[test]
    fn handle_budget_is_reclaimed_only_by_matching_release() {
        let (_dir, fs) = scratch();
        let ino = lookup(&fs, b"hello.txt").unwrap().inode;
        let mut handles = Vec::new();
        for _ in 0..SESSION_LIMIT {
            handles.push(fs.open(&ctx(), ino, 0, 0).unwrap().0.unwrap());
        }
        fs.inner.lock().forget_handle(ROOT_ID, handles[0]);
        assert!(fs.inner.lock().file_handle(ino, handles[0]).is_ok());
        fs.forget(&ctx(), ino, 1);
        for handle in handles {
            fs.inner.lock().forget_handle(ino, handle);
        }
        assert!(!fs.inner.lock().inodes.contains_key(&ino));
        assert!(fs.inner.lock().handles_by_inode.is_empty());
        assert!(fs.opendir(&ctx(), ROOT_ID, 0).is_ok());
    }

    #[test]
    fn create_existing_regular_file_uses_vetted_inode() {
        let (dir, fs) = scratch();
        let (entry, handle, _, _) = fs
            .create(
                &ctx(),
                ROOT_ID,
                c"hello.txt",
                CreateIn {
                    flags: (libc::O_RDWR | libc::O_TRUNC) as u32,
                    mode: 0o600,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(entry.attr.st_size, 0);
        assert!(
            fs.inner
                .lock()
                .file_handle(entry.inode, handle.unwrap())
                .is_ok()
        );
        assert!(
            std::fs::read(dir.path().join("hello.txt"))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn lookup_rejects_escapes_and_odd_names() {
        let (_dir, fs) = scratch();
        for bad in [&b".."[..], b".", b"", b"a/b", b"hello.txt/."] {
            let err = match lookup(&fs, bad) {
                Err(e) => e,
                Ok(_) => panic!("{bad:?} must not resolve"),
            };
            assert!(
                err.raw_os_error() == Some(libc::EINVAL)
                    || err.raw_os_error() == Some(libc::ENOENT),
                "{bad:?}: {err}"
            );
        }
        // A name that does not exist is a plain miss.
        assert_eq!(
            lookup(&fs, b"missing").unwrap_err().raw_os_error(),
            Some(libc::ENOENT)
        );
    }

    #[test]
    fn lookup_walks_directories_one_component_at_a_time() {
        let (_dir, fs) = scratch();
        let sub = lookup(&fs, b"sub").unwrap();
        let nested = FileSystem::lookup(&fs, &ctx(), sub.inode, &name(b"nested.txt")).unwrap();
        assert!(nested.attr.st_mode & libc::S_IFMT == libc::S_IFREG);
    }

    #[test]
    fn symlinks_are_served_not_followed() {
        let (_dir, fs) = scratch();
        let link = lookup(&fs, b"link").unwrap();
        assert!(link.attr.st_mode & libc::S_IFMT == libc::S_IFLNK);
        // The target is data, not a traversal: reading it returns the name.
        let target = FileSystem::readlink(&fs, &ctx(), link.inode).unwrap();
        assert_eq!(target, b"hello.txt");
        // Even a symlink pointing out of the share resolves as text; the
        // guest walks it inside its own tree.
        std::os::unix::fs::symlink("../../etc/passwd", _dir.path().join("escape")).unwrap();
        let escape = lookup(&fs, b"escape").unwrap();
        assert_eq!(
            FileSystem::readlink(&fs, &ctx(), escape.inode).unwrap(),
            b"../../etc/passwd"
        );
    }

    #[test]
    fn open_read_write_round_trip() {
        let (_dir, fs) = scratch();
        let entry = lookup(&fs, b"hello.txt").unwrap();
        let (handle, _, _) =
            FileSystem::open(&fs, &ctx(), entry.inode, libc::O_RDONLY as u32, 0).unwrap();
        let handle = handle.unwrap();

        // Read through the zero-copy path used on the queue: a memory
        // buffer standing in for the writable descriptors.
        let mut served = Vec::new();
        let mut writer = SinkWriter(&mut served);
        let n =
            FileSystem::read(&fs, &ctx(), entry.inode, handle, &mut writer, 5, 0, None, 0).unwrap();
        assert_eq!(n, 5);
        assert_eq!(&served[..5], b"hello");

        // Write through the zero-copy reader path.
        let (handle, _, _) =
            FileSystem::open(&fs, &ctx(), entry.inode, libc::O_RDWR as u32, 0).unwrap();
        let handle = handle.unwrap();
        let data = b"HELLO";
        let mut reader = SliceReader(data);
        let n = FileSystem::write(
            &fs,
            &ctx(),
            entry.inode,
            handle,
            &mut reader,
            data.len() as u32,
            0,
            None,
            false,
            0,
            0,
        )
        .unwrap();
        assert_eq!(n, data.len());
        assert_eq!(
            std::fs::read(_dir.path().join("hello.txt")).unwrap(),
            b"HELLO share\n"
        );
    }

    #[test]
    fn append_and_shared_page_write_match_local_file() {
        let (dir, fs) = scratch();
        fs.init(FsOptions::all()).unwrap();
        let path = dir.path().join("hello.txt");
        let local = dir.path().join("local");
        let initial = [b'a'; 8192];
        std::fs::write(&path, initial).unwrap();
        std::fs::write(&local, initial).unwrap();

        let mut appender = File::options().append(true).open(&local).unwrap();
        let mapped = File::options().read(true).write(true).open(&local).unwrap();
        // SAFETY: the file covers the mapping and stays open and untruncated.
        let addr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                initial.len(),
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                mapped.as_raw_fd(),
                0,
            )
        };
        assert_ne!(addr, libc::MAP_FAILED);
        appender.write_all(b"tail").unwrap();
        // SAFETY: byte 4096 is in the writable mapping, unused after munmap.
        unsafe {
            addr.cast::<u8>().add(4096).write(b'b');
            assert_eq!(libc::munmap(addr, initial.len()), 0);
        }

        let ino = lookup(&fs, b"hello.txt").unwrap().inode;
        let flags = (libc::O_WRONLY | libc::O_APPEND) as u32;
        let append = fs.open(&ctx(), ino, flags, 0).unwrap().0.unwrap();
        let mapping = fs
            .open(&ctx(), ino, libc::O_RDWR as u32, 0)
            .unwrap()
            .0
            .unwrap();
        let mut page = Vec::new();
        fs.read(
            &ctx(),
            ino,
            mapping,
            &mut SinkWriter(&mut page),
            4096,
            4096,
            None,
            0,
        )
        .unwrap();
        assert_eq!(page.len(), 4096);
        page[0] = b'b';
        // FUSE may send the dirty page through the other writable handle.
        let writes = [(b"tail".as_slice(), 8192, false), (&page[..], 4096, true)];
        for (data, offset, delayed) in writes {
            let n = fs
                .write(
                    &ctx(),
                    ino,
                    append,
                    &mut SliceReader(data),
                    data.len() as u32,
                    offset,
                    None,
                    delayed,
                    flags,
                    0,
                )
                .unwrap();
            assert_eq!(n, data.len());
        }
        let actual = std::fs::read(path).unwrap();
        let expected = std::fs::read(local).unwrap();
        assert_eq!(actual.len(), expected.len());
        assert_eq!(actual, expected);
    }

    #[test]
    fn append_uses_host_eof_instead_of_stale_guest_offset() {
        let (dir, fs) = scratch();
        fs.init(FsOptions::all()).unwrap();
        let entry = lookup(&fs, b"hello.txt").unwrap();
        let guest_offset = entry.attr.st_size as u64;
        let (handle, _, _) = fs
            .open(
                &ctx(),
                entry.inode,
                (libc::O_WRONLY | libc::O_APPEND) as u32,
                0,
            )
            .unwrap();
        std::fs::OpenOptions::new()
            .append(true)
            .open(dir.path().join("hello.txt"))
            .unwrap()
            .write_all(b"host append\n")
            .unwrap();
        let data = b"guest append\n";
        let written = fs
            .write(
                &ctx(),
                entry.inode,
                handle.unwrap(),
                &mut SliceReader(data),
                data.len() as u32,
                guest_offset,
                None,
                false,
                (libc::O_WRONLY | libc::O_APPEND) as u32,
                0,
            )
            .unwrap();
        assert_eq!(written, data.len());
        assert_eq!(
            std::fs::read(dir.path().join("hello.txt")).unwrap(),
            b"hello share\nhost append\nguest append\n"
        );
    }

    #[test]
    fn append_handle_under_writeback_honours_the_write_offset() {
        let (dir, _) = scratch();
        let fs = restored_writeback(&dir);
        let path = dir.path().join("append.txt");
        std::fs::File::create(&path).unwrap();
        let inode = lookup(&fs, b"append.txt").unwrap().inode;
        let (handle, _, _) = fs
            .open(&ctx(), inode, (libc::O_WRONLY | libc::O_APPEND) as u32, 0)
            .unwrap();
        let handle = handle.unwrap();

        for data in [b"a\n".as_slice(), b"a\nb\n".as_slice()] {
            let written = fs
                .write(
                    &ctx(),
                    inode,
                    handle,
                    &mut SliceReader(data),
                    data.len() as u32,
                    0,
                    None,
                    true,
                    0,
                    0,
                )
                .unwrap();
            assert_eq!(written, data.len());
        }
        assert_eq!(std::fs::read(path).unwrap(), b"a\nb\n");
    }

    #[test]
    fn restored_writeback_session_creates_handles_without_host_append() {
        let (dir, _) = scratch();
        let fs = restored_writeback(&dir);
        let restored = PassthroughFs::new(dir.path().to_path_buf(), false).unwrap();
        restored.restore_state(&fs.save_state()).unwrap();
        let (entry, handle, _, _) = restored
            .create(
                &ctx(),
                ROOT_ID,
                &name(b"append.txt"),
                CreateIn {
                    flags: (libc::O_WRONLY | libc::O_APPEND) as u32,
                    mode: 0o600,
                    ..Default::default()
                },
            )
            .unwrap();
        let file = restored
            .inner
            .lock()
            .file_handle(entry.inode, handle.unwrap())
            .unwrap();
        // SAFETY: F_GETFL takes no third argument and the fd is owned.
        let flags = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) };
        assert_ne!(flags, -1);
        assert_eq!(flags & libc::O_APPEND, 0);
    }

    #[test]
    fn guest_io_hints_do_not_reach_host_descriptors() {
        let (_dir, fs) = scratch();
        let ino = lookup(&fs, b"hello.txt").unwrap().inode;
        let hints = libc::O_NOATIME | libc::O_DIRECT;
        let (handle, _, _) = fs.open(&ctx(), ino, hints as u32, 0).unwrap();
        let file = fs.inner.lock().file_handle(ino, handle.unwrap()).unwrap();
        // SAFETY: F_GETFL takes no third argument and the fd is owned.
        let actual = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) };
        assert_ne!(actual, -1);
        assert_eq!(actual & hints, 0);
    }

    #[test]
    fn synchronous_open_flags_survive_open_and_restore() {
        let (_dir, fs) = scratch();
        let ino = lookup(&fs, b"hello.txt").unwrap().inode;
        for flag in [libc::O_SYNC, libc::O_DSYNC] {
            let (handle, _, _) = fs
                .open(&ctx(), ino, (libc::O_WRONLY | flag) as u32, 0)
                .unwrap();
            for restored in [false, true] {
                if restored {
                    fs.restore_state(&fs.save_state()).unwrap();
                }
                let file = fs.inner.lock().file_handle(ino, handle.unwrap()).unwrap();
                // SAFETY: F_GETFL takes no third argument and the fd is owned.
                let actual = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) };
                assert_ne!(actual, -1);
                assert_eq!(actual & flag, flag);
            }
        }
    }

    /// A `ZeroCopyWriter` into a buffer, for driving reads off the queue.
    pub(in crate::virtio::fs) struct SinkWriter<'a>(pub &'a mut Vec<u8>);

    impl std::io::Write for SinkWriter<'_> {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl ZeroCopyWriter for SinkWriter<'_> {
        fn write_from(
            &mut self,
            f: &mut dyn crate::virtio::fs::fuse::file_traits::FileReadWriteVolatile,
            count: usize,
            off: u64,
        ) -> io::Result<usize> {
            // Stand in for the writable descriptors: read the file into a
            // buffer a volatile slice points at.
            let mut buf = vec![0u8; count];
            // SAFETY: `buf` outlives the call; the length matches.
            let slice = unsafe { FileVolatileSlice::from_raw_ptr(buf.as_mut_ptr(), buf.len()) };
            let n = f.read_at_volatile(slice, off)?;
            self.0.extend_from_slice(&buf[..n]);
            Ok(n)
        }

        fn available_bytes(&self) -> usize {
            usize::MAX
        }
    }

    /// A `ZeroCopyReader` over a buffer, for driving writes onto the queue.
    pub(in crate::virtio::fs) struct SliceReader<'a>(pub &'a [u8]);

    impl std::io::Read for SliceReader<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = buf.len().min(self.0.len());
            buf[..n].copy_from_slice(&self.0[..n]);
            self.0 = &self.0[n..];
            Ok(n)
        }
    }

    impl ZeroCopyReader for SliceReader<'_> {
        fn read_to(
            &mut self,
            f: &mut dyn crate::virtio::fs::fuse::file_traits::FileReadWriteVolatile,
            count: usize,
            off: u64,
        ) -> io::Result<usize> {
            let want = count.min(self.0.len());
            let mut consumed = vec![0u8; want];
            std::io::Read::read_exact(self, &mut consumed)?;
            // Hand the file a volatile view of the bytes, as the queue would.
            // SAFETY: `consumed` outlives the call; the length matches.
            let slice = unsafe {
                FileVolatileSlice::from_raw_ptr(consumed.as_ptr().cast_mut(), consumed.len())
            };
            f.write_at_volatile(slice, off)?;
            Ok(consumed.len())
        }
    }

    #[test]
    fn create_unlink_and_mkdir() {
        let (dir, fs) = scratch();
        let (entry, handle, _, _) = FileSystem::create(
            &fs,
            &ctx(),
            ROOT_ID,
            &name(b"new.txt"),
            CreateIn {
                flags: libc::O_RDWR as u32,
                mode: 0o644,
                fuse_flags: 0,
                umask: 0o022,
            },
        )
        .unwrap();
        assert!(handle.is_some());
        assert!(dir.path().join("new.txt").is_file());

        FileSystem::mkdir(&fs, &ctx(), ROOT_ID, &name(b"dir"), 0o755, 0o022).unwrap();
        assert!(dir.path().join("dir").is_dir());

        FileSystem::unlink(&fs, &ctx(), ROOT_ID, &name(b"new.txt")).unwrap();
        assert!(!dir.path().join("new.txt").exists());

        // The handle outlives the name: the guest keeps reading the file it
        // opened, the way an unlinked open file behaves.
        let (st, _) = FileSystem::getattr(&fs, &ctx(), entry.inode, handle).unwrap();
        assert!(st.st_mode & libc::S_IFMT == libc::S_IFREG);
    }

    #[test]
    fn readdir_agrees_with_lookup_without_taking_references() {
        let (_dir, fs) = scratch();
        let handle = fs.opendir(&ctx(), ROOT_ID, 0).unwrap().0.unwrap();
        let list = || {
            let mut entries = HashMap::new();
            fs.readdir(&ctx(), ROOT_ID, handle, 4096, 0, &mut |d| {
                entries.insert(d.name.to_vec(), d.ino);
                Ok(d.name.len() + 24)
            })
            .unwrap();
            entries
        };
        let listed = list();
        assert_eq!(listed.len(), 3);
        assert_eq!(list(), listed);
        assert_eq!(fs.inner.lock().inodes.len(), 1);
        for (name, ino) in &listed {
            let entry = lookup(&fs, name).unwrap();
            assert_eq!(entry.inode, *ino);
            assert_eq!(entry.attr.st_ino, *ino);
            assert_eq!(fs.inner.lock().inodes[ino].lookups, 1);
        }
        assert_eq!(list(), listed);
    }

    #[test]
    fn readdir_and_lookup_agree_after_host_replacement() {
        let (dir, fs) = scratch();
        let old = lookup(&fs, b"hello.txt").unwrap().inode;
        let new = dir.path().join("new");
        std::fs::write(&new, b"replacement").unwrap();
        std::fs::rename(new, dir.path().join("hello.txt")).unwrap();

        let handle = fs.opendir(&ctx(), ROOT_ID, 0).unwrap().0.unwrap();
        let mut listed = None;
        fs.readdir(&ctx(), ROOT_ID, handle, 4096, 0, &mut |d| {
            if d.name == b"hello.txt" {
                listed = Some(d.ino);
            }
            Ok(d.name.len() + 24)
        })
        .unwrap();
        let ino = listed.unwrap();
        assert_ne!(ino, old);
        assert_eq!(lookup(&fs, b"hello.txt").unwrap().inode, ino);
    }

    #[test]
    fn readdir_serves_entries_with_cookies() {
        let (_dir, fs) = scratch();
        let (handle, _) = FileSystem::opendir(&fs, &ctx(), ROOT_ID, libc::O_RDONLY as u32).unwrap();
        let handle = handle.unwrap();
        let mut names = Vec::new();
        let mut offset = 0;
        loop {
            let mut batch: Vec<(u64, Vec<u8>)> = Vec::new();
            let before = names.len();
            FileSystem::readdir(&fs, &ctx(), ROOT_ID, handle, 128, offset, &mut |d| {
                batch.push((d.offset, d.name.to_vec()));
                Ok(d.name.len() + 24)
            })
            .unwrap();
            if batch.is_empty() && names.len() == before {
                break;
            }
            names.extend(batch.iter().map(|(_, n)| n.clone()));
            match batch.last() {
                Some((next, _)) => offset = *next,
                None => break,
            }
        }
        names.sort();
        assert_eq!(
            names,
            vec![b"hello.txt".to_vec(), b"link".to_vec(), b"sub".to_vec()]
        );
        FileSystem::releasedir(&fs, &ctx(), ROOT_ID, 0, handle).unwrap();
    }

    #[test]
    fn readdirplus_does_not_leak_the_entry_that_did_not_fit() {
        let (_dir, fs) = scratch();
        let (handle, _) = FileSystem::opendir(&fs, &ctx(), ROOT_ID, libc::O_RDONLY as u32).unwrap();
        let handle = handle.unwrap();
        // The reply buffer takes one entry and refuses the second.
        let mut offered: Vec<(Vec<u8>, u64)> = Vec::new();
        FileSystem::readdirplus(&fs, &ctx(), ROOT_ID, handle, 4096, 0, &mut |d, e| {
            offered.push((d.name.to_vec(), e.inode));
            Ok(if offered.len() == 1 { 160 } else { 0 })
        })
        .unwrap();
        assert_eq!(offered.len(), 2, "one entry served, one refused");
        let session = fs.inner.lock();
        let (taken, taken_ino) = &offered[0];
        let (refused, refused_ino) = &offered[1];
        // The served entry keeps the lookup the guest will FORGET.
        assert_eq!(
            session.by_path.get(Path::new(OsStr::from_bytes(taken))),
            Some(taken_ino)
        );
        assert_eq!(session.inodes[taken_ino].lookups, 1);
        // The guest never saw the refused one and sends no FORGET for it.
        assert!(
            !session
                .by_path
                .contains_key(Path::new(OsStr::from_bytes(refused))),
            "the entry that did not fit is still in the inode table"
        );
        assert!(!session.inodes.contains_key(refused_ino));
        assert_eq!(session.inodes.len(), 2, "the root and the served entry");
    }

    #[test]
    fn readdirplus_takes_back_its_lookups_when_the_request_fails() {
        let (_dir, fs) = scratch();
        let known = lookup(&fs, b"hello.txt").unwrap().inode;
        let (handle, _) = FileSystem::opendir(&fs, &ctx(), ROOT_ID, libc::O_RDONLY as u32).unwrap();
        let handle = handle.unwrap();
        // The reply is the error alone: the guest sees no entry of it.
        let mut offered = 0;
        let err = FileSystem::readdirplus(&fs, &ctx(), ROOT_ID, handle, 4096, 0, &mut |_, _| {
            offered += 1;
            if offered == 3 {
                Err(io::Error::from_raw_os_error(libc::EOVERFLOW))
            } else {
                Ok(160)
            }
        })
        .unwrap_err();
        assert_eq!(err.raw_os_error(), Some(libc::EOVERFLOW));
        let session = fs.inner.lock();
        // Only what the guest looked up before the request stays.
        assert_eq!(session.inodes.len(), 2);
        assert_eq!(session.inodes[&known].lookups, 1);
    }

    #[test]
    fn readdirplus_reports_a_full_inode_table() {
        const FILES: usize = 40;
        let dir = tempfile::tempdir().unwrap();
        let fs = PassthroughFs::new(dir.path().to_path_buf(), false).unwrap();
        for n in 0..FILES {
            std::fs::write(dir.path().join(format!("f{n:02}")), []).unwrap();
        }
        let (handle, _) = FileSystem::opendir(&fs, &ctx(), ROOT_ID, libc::O_RDONLY as u32).unwrap();
        let handle = handle.unwrap();
        // List to the end the way the guest does, and never FORGET: either
        // every file is listed or the guest is told the table is full.
        let mut names = Vec::new();
        let mut offset = 0;
        let mut error = None;
        for _ in 0..=FILES {
            let mut last = None;
            let result =
                FileSystem::readdirplus(&fs, &ctx(), ROOT_ID, handle, 4096, offset, &mut |d, _| {
                    names.push(d.name.to_vec());
                    last = Some(d.offset);
                    Ok(d.name.len() + 152)
                });
            if let Err(e) = result {
                // A failed request served nothing.
                assert_eq!(last, None);
                error = Some(e.raw_os_error());
                break;
            }
            match last {
                Some(next) => offset = next,
                None => break,
            }
        }
        if error.is_none() {
            assert_eq!(
                names.len(),
                FILES,
                "a listing with no error leaves files out"
            );
        } else {
            assert_eq!(error, Some(Some(libc::ENFILE)));
            // What was listed is what the table holds beside the root.
            assert_eq!(names.len(), SESSION_LIMIT - 1);
            assert_eq!(fs.inner.lock().inodes.len(), SESSION_LIMIT);
        }
    }

    /// List one directory handle to its end through the cookies, the way
    /// the guest does: each request resumes at the last entry it took.
    fn list_all(fs: &PassthroughFs, handle: u64, size: u32) -> Vec<Vec<u8>> {
        let mut names = Vec::new();
        let mut offset = 0;
        loop {
            let mut last = None;
            FileSystem::readdir(fs, &ctx(), ROOT_ID, handle, size, offset, &mut |d| {
                names.push(d.name.to_vec());
                last = Some(d.offset);
                Ok(d.name.len() + 24)
            })
            .unwrap();
            match last {
                Some(next) => offset = next,
                None => return names,
            }
        }
    }

    #[test]
    fn directory_caches_are_bounded_across_handles() {
        const FILES: usize = 2000;
        let (dir, fs) = scratch();
        for n in 0..FILES {
            std::fs::write(dir.path().join(format!("f{n:04}")), []).unwrap();
        }
        // Every handle the share admits, each read one time from the start.
        let mut handles = Vec::new();
        for _ in 0..SESSION_LIMIT {
            let (handle, _) =
                FileSystem::opendir(&fs, &ctx(), ROOT_ID, libc::O_RDONLY as u32).unwrap();
            let handle = handle.unwrap();
            let mut served = 0;
            FileSystem::readdir(&fs, &ctx(), ROOT_ID, handle, 4096, 0, &mut |d| {
                served += 1;
                Ok(d.name.len() + 24)
            })
            .unwrap();
            assert!(served > 0);
            handles.push(handle);
        }
        // The budget: what the session holds between requests must not grow
        // with the number of handles. One listing's worth is the ceiling.
        let held = fs.inner.lock().held_dirents();
        assert!(
            held <= FILES,
            "{} handles hold {held} directory entries",
            handles.len()
        );
        // A bounded server still lists the whole directory on every handle.
        for handle in handles {
            let mut names = list_all(&fs, handle, 4096);
            names.sort();
            names.dedup();
            assert_eq!(names.len(), FILES + 3);
            assert!(fs.inner.lock().held_dirents() <= 2 * SESSION_LIMIT);
            FileSystem::releasedir(&fs, &ctx(), ROOT_ID, 0, handle).unwrap();
        }
    }

    #[test]
    fn readdir_handles_mixed_record_lengths() {
        let (dir, fs) = scratch();
        let expected = (1..=64).map(|n| "x".repeat(n)).collect::<Vec<_>>();
        for name in &expected {
            std::fs::write(dir.path().join(name), []).unwrap();
        }
        let (handle, _) = FileSystem::opendir(&fs, &ctx(), ROOT_ID, libc::O_RDONLY as u32).unwrap();
        let handle = handle.unwrap();
        let mut names = Vec::new();
        FileSystem::readdir(&fs, &ctx(), ROOT_ID, handle, 65536, 0, &mut |d| {
            names.push(d.name.to_vec());
            Ok(d.name.len() + 24)
        })
        .unwrap();
        for name in expected {
            assert!(names.contains(&name.into_bytes()));
        }
        FileSystem::releasedir(&fs, &ctx(), ROOT_ID, 0, handle).unwrap();
    }

    #[test]
    fn forget_reaps_inodes_but_handles_keep_them() {
        let (_dir, fs) = scratch();
        let entry = lookup(&fs, b"hello.txt").unwrap();
        let (handle, _, _) =
            FileSystem::open(&fs, &ctx(), entry.inode, libc::O_RDONLY as u32, 0).unwrap();
        // Burn every lookup; the open handle must keep the inode alive.
        FileSystem::forget(&fs, &ctx(), entry.inode, entry.inode);
        let (st, _) = FileSystem::getattr(&fs, &ctx(), entry.inode, handle).unwrap();
        assert_eq!(st.st_ino, entry.inode);
        // Releasing the handle lets the last reference go.
        FileSystem::release(
            &fs,
            &ctx(),
            entry.inode,
            0,
            handle.unwrap(),
            false,
            false,
            None,
        )
        .unwrap();
        assert_eq!(
            FileSystem::getattr(&fs, &ctx(), entry.inode, None)
                .unwrap_err()
                .raw_os_error(),
            Some(libc::ENOENT)
        );
    }

    #[test]
    fn read_only_shares_refuse_every_mutation() {
        let dir = tempfile::tempdir().unwrap();
        let fs = PassthroughFs::new(dir.path().to_path_buf(), true).unwrap();
        std::fs::write(dir.path().join("file"), b"data").unwrap();
        let entry = lookup(&fs, b"file").unwrap();

        let err = FileSystem::open(&fs, &ctx(), entry.inode, libc::O_WRONLY as u32, 0).unwrap_err();
        assert_eq!(err.raw_os_error(), Some(libc::EROFS));

        fn expect_erofs(result: io::Result<impl Sized>) {
            let Err(err) = result else {
                panic!("a read-only share must refuse every mutation");
            };
            assert_eq!(err.raw_os_error(), Some(libc::EROFS), "{err}");
        }
        expect_erofs(FileSystem::mkdir(
            &fs,
            &ctx(),
            ROOT_ID,
            &name(b"d"),
            0o755,
            0,
        ));
        expect_erofs(FileSystem::unlink(&fs, &ctx(), ROOT_ID, &name(b"file")));
        expect_erofs(FileSystem::symlink(
            &fs,
            &ctx(),
            &name(b"x"),
            ROOT_ID,
            &name(b"l"),
        ));
        // SAFETY: stat64 is POD; zeroing is its init.
        let mut attr: stat64 = unsafe { std::mem::zeroed() };
        attr.st_size = 0;
        expect_erofs(FileSystem::setattr(
            &fs,
            &ctx(),
            entry.inode,
            attr,
            None,
            SetattrValid::SIZE,
        ));
        expect_erofs(FileSystem::create(
            &fs,
            &ctx(),
            ROOT_ID,
            &name(b"c"),
            CreateIn {
                flags: libc::O_WRONLY as u32,
                mode: 0o644,
                fuse_flags: 0,
                umask: 0,
            },
        ));

        // Reads still work.
        let (handle, _, _) =
            FileSystem::open(&fs, &ctx(), entry.inode, libc::O_RDONLY as u32, 0).unwrap();
        assert!(handle.is_some());
    }

    #[test]
    fn setattr_changes_size_and_times() {
        let (dir, fs) = scratch();
        let entry = lookup(&fs, b"hello.txt").unwrap();
        let mut attr = FileSystem::getattr(&fs, &ctx(), entry.inode, None)
            .unwrap()
            .0;
        attr.st_size = 4;
        let (st, _) =
            FileSystem::setattr(&fs, &ctx(), entry.inode, attr, None, SetattrValid::SIZE).unwrap();
        assert_eq!(st.st_size, 4);
        assert_eq!(
            std::fs::read(dir.path().join("hello.txt")).unwrap(),
            b"hell"
        );
    }

    /// F19 of the virtio devices review: `ftruncate(2)` works on a writable
    /// descriptor whatever the mode of the file, so a SETATTR that carries
    /// the handle truncates through it.
    #[test]
    fn ftruncate_through_a_handle_ignores_the_file_mode() {
        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } == 0 {
            // Root opens a 0400 file for writing, so the fault does not show.
            return;
        }
        let (dir, fs) = scratch();
        let (entry, handle, _, _) = fs
            .create(
                &ctx(),
                ROOT_ID,
                c"readonly",
                CreateIn {
                    flags: libc::O_RDWR as u32,
                    mode: 0o400,
                    ..Default::default()
                },
            )
            .unwrap();
        let handle = handle.unwrap();
        {
            use std::os::unix::fs::FileExt;
            let file = fs.inner.lock().file_handle(entry.inode, handle).unwrap();
            file.write_all_at(b"content", 0).unwrap();
        }
        let mut attr = entry.attr;
        attr.st_size = 3;
        let (st, _) = fs
            .setattr(&ctx(), entry.inode, attr, Some(handle), SetattrValid::SIZE)
            .unwrap();
        assert_eq!(st.st_size, 3);
        assert_eq!(std::fs::read(dir.path().join("readonly")).unwrap(), b"con");

        // Without the handle the mode of the file decides, as truncate(2).
        attr.st_size = 0;
        assert_eq!(
            fs.setattr(&ctx(), entry.inode, attr, None, SetattrValid::SIZE)
                .unwrap_err()
                .raw_os_error(),
            Some(libc::EACCES)
        );
        // A handle that is not open for writing does not truncate either.
        let (reader, _, _) = fs
            .open(&ctx(), entry.inode, libc::O_RDONLY as u32, 0)
            .unwrap();
        assert_eq!(
            fs.setattr(&ctx(), entry.inode, attr, reader, SetattrValid::SIZE)
                .unwrap_err()
                .raw_os_error(),
            Some(libc::EACCES)
        );
        assert_eq!(std::fs::read(dir.path().join("readonly")).unwrap(), b"con");
    }

    #[test]
    fn statfs_reports_the_share() {
        let (_dir, fs) = scratch();
        let st = FileSystem::statfs(&fs, &ctx(), ROOT_ID).unwrap();
        assert!(st.f_bsize > 0);
    }

    #[test]
    fn session_state_round_trips_by_path() {
        let (dir, fs) = scratch();
        // Open a file and a directory, leave inodes live.
        let hello = lookup(&fs, b"hello.txt").unwrap();
        let (file_handle, _, _) =
            FileSystem::open(&fs, &ctx(), hello.inode, libc::O_RDWR as u32, 0).unwrap();
        let sub = lookup(&fs, b"sub").unwrap();
        let (dir_handle, _) =
            FileSystem::opendir(&fs, &ctx(), sub.inode, libc::O_RDONLY as u32).unwrap();
        let nested = FileSystem::lookup(&fs, &ctx(), sub.inode, &name(b"nested.txt")).unwrap();
        let state = fs.save_state();

        // Restore into a fresh filesystem over the same directory: same
        // inodes, same handles, contents readable through both.
        let fs2 = PassthroughFs::new(dir.path().to_path_buf(), false).unwrap();
        fs2.restore_state(&state).unwrap();
        let mut served = Vec::new();
        let mut writer = SinkWriter(&mut served);
        FileSystem::read(
            &fs2,
            &ctx(),
            hello.inode,
            file_handle.unwrap(),
            &mut writer,
            u32::MAX,
            0,
            None,
            0,
        )
        .unwrap();
        assert_eq!(served, b"hello share\n");
        let (st, _) = FileSystem::getattr(&fs2, &ctx(), nested.inode, None).unwrap();
        assert!(st.st_mode & libc::S_IFMT == libc::S_IFREG);
        // The old server still works too: the two sessions are
        // independent copies of the same tree.
        assert!(dir_handle.is_some());
    }

    #[test]
    fn restore_marks_missing_paths_dead() {
        let (dir, fs) = scratch();
        let hello = lookup(&fs, b"hello.txt").unwrap();
        let state = fs.save_state();
        std::fs::remove_file(dir.path().join("hello.txt")).unwrap();

        let fs2 = PassthroughFs::new(dir.path().to_path_buf(), false).unwrap();
        fs2.restore_state(&state).unwrap();
        // The inode restored but answers ENOENT, like virtiofsd's
        // find-paths over a vanished file.
        assert_eq!(
            FileSystem::getattr(&fs2, &ctx(), hello.inode, None)
                .unwrap_err()
                .raw_os_error(),
            Some(libc::ENOENT)
        );
        // The root survives.
        let entry = lookup(&fs2, b"sub").unwrap();
        assert!(entry.attr.st_mode & libc::S_IFMT == libc::S_IFDIR);
    }

    #[test]
    fn restored_handle_on_a_vanished_file_fails_io() {
        let (dir, fs) = scratch();
        let entry = lookup(&fs, b"hello.txt").unwrap();
        let (handle, _, _) =
            FileSystem::open(&fs, &ctx(), entry.inode, libc::O_RDWR as u32, 0).unwrap();
        let handle = handle.unwrap();
        let state = fs.save_state();
        std::fs::remove_file(dir.path().join("hello.txt")).unwrap();

        let restored = PassthroughFs::new(dir.path().to_path_buf(), false).unwrap();
        restored.restore_state(&state).unwrap();
        let data = b"lost write";
        let write = FileSystem::write(
            &restored,
            &ctx(),
            entry.inode,
            handle,
            &mut SliceReader(data),
            data.len() as u32,
            0,
            None,
            false,
            0,
            0,
        );
        assert_eq!(
            write.map_err(|err| err.raw_os_error()),
            Err(Some(libc::ESTALE))
        );
        let mut served = Vec::new();
        let read = FileSystem::read(
            &restored,
            &ctx(),
            entry.inode,
            handle,
            &mut SinkWriter(&mut served),
            1,
            0,
            None,
            0,
        );
        assert_eq!(
            read.map_err(|err| err.raw_os_error()),
            Err(Some(libc::ESTALE))
        );
        let sync = FileSystem::fsync(&restored, &ctx(), entry.inode, false, handle);
        assert_eq!(
            sync.map_err(|err| err.raw_os_error()),
            Err(Some(libc::ESTALE))
        );
    }

    #[test]
    fn restore_refuses_tampered_state() {
        let (_dir, fs) = scratch();
        let state = fs.save_state();
        let fs2 =
            PassthroughFs::new(tempfile::tempdir().unwrap().path().to_path_buf(), false).unwrap();
        assert!(fs2.restore_state(&state[..state.len() - 1]).is_err());
        assert!(fs2.restore_state(&[0u8; 12]).is_err());
    }

    #[test]
    fn write_through_the_open_handle_persists() {
        let (dir, fs) = scratch();
        let (entry, handle, _, _) = FileSystem::create(
            &fs,
            &ctx(),
            ROOT_ID,
            &name(b"log.txt"),
            CreateIn {
                flags: libc::O_WRONLY as u32,
                mode: 0o600,
                fuse_flags: 0,
                umask: 0,
            },
        )
        .unwrap();
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(dir.path().join("log.txt"))
            .unwrap();
        // The same bytes the queue would hand the write op.
        file.write_all(b"0123456789").unwrap();
        FileSystem::fsync(&fs, &ctx(), entry.inode, false, handle.unwrap()).unwrap();
        let mut attr = FileSystem::getattr(&fs, &ctx(), entry.inode, None)
            .unwrap()
            .0;
        attr.st_mode = 0o600;
        let (st, _) =
            FileSystem::setattr(&fs, &ctx(), entry.inode, attr, None, SetattrValid::MODE).unwrap();
        assert_eq!(st.st_mode & 0o777, 0o600);
        assert_eq!(
            std::fs::metadata(dir.path().join("log.txt"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }

    /// Read the whole of inode `ino` through a fresh read-only handle.
    fn read_all(fs: &PassthroughFs, ino: u64) -> Vec<u8> {
        let (handle, _, _) = FileSystem::open(fs, &ctx(), ino, libc::O_RDONLY as u32, 0).unwrap();
        let mut served = Vec::new();
        let mut writer = SinkWriter(&mut served);
        let n = FileSystem::read(
            fs,
            &ctx(),
            ino,
            handle.unwrap(),
            &mut writer,
            64,
            0,
            None,
            0,
        )
        .unwrap();
        served.truncate(n);
        served
    }

    fn create_in() -> CreateIn {
        CreateIn {
            flags: libc::O_RDWR as u32,
            mode: 0o644,
            fuse_flags: 0,
            umask: 0o022,
        }
    }

    #[test]
    fn rename_then_create_at_old_name_keeps_the_renamed_inode() {
        let (dir, fs) = scratch();
        let moved = lookup(&fs, b"hello.txt").unwrap().inode;
        FileSystem::rename(
            &fs,
            &ctx(),
            ROOT_ID,
            &name(b"hello.txt"),
            ROOT_ID,
            &name(b"moved"),
            0,
        )
        .unwrap();

        let (created, _, _, _) =
            FileSystem::create(&fs, &ctx(), ROOT_ID, &name(b"hello.txt"), create_in()).unwrap();
        std::fs::write(dir.path().join("hello.txt"), b"new").unwrap();

        // Two files, two node ids: the one the guest held follows the file
        // to its new name, and the old name is a new inode.
        assert_ne!(created.inode, moved);
        assert_eq!(read_all(&fs, moved), b"hello share\n");
        assert_eq!(read_all(&fs, created.inode), b"new");
        assert_eq!(lookup(&fs, b"moved").unwrap().inode, moved);
        assert_eq!(lookup(&fs, b"hello.txt").unwrap().inode, created.inode);
    }

    #[test]
    fn rename_carries_a_directory_subtree_and_a_symlink() {
        let (dir, fs) = scratch();
        let sub = lookup(&fs, b"sub").unwrap().inode;
        let nested = FileSystem::lookup(&fs, &ctx(), sub, &name(b"nested.txt"))
            .unwrap()
            .inode;
        let link = lookup(&fs, b"link").unwrap().inode;
        for (old, new) in [(&b"sub"[..], &b"dir2"[..]), (b"link", b"link2")] {
            FileSystem::rename(&fs, &ctx(), ROOT_ID, &name(old), ROOT_ID, &name(new), 0).unwrap();
        }

        // The old names are taken again by other files.
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub/nested.txt"), b"other\n").unwrap();
        std::os::unix::fs::symlink("elsewhere", dir.path().join("link")).unwrap();
        let sub2 = lookup(&fs, b"sub").unwrap().inode;
        assert_ne!(sub2, sub);
        let nested2 = FileSystem::lookup(&fs, &ctx(), sub2, &name(b"nested.txt"))
            .unwrap()
            .inode;
        assert_ne!(nested2, nested);
        assert_ne!(lookup(&fs, b"link").unwrap().inode, link);

        assert_eq!(lookup(&fs, b"dir2").unwrap().inode, sub);
        assert_eq!(
            FileSystem::lookup(&fs, &ctx(), sub, &name(b"nested.txt"))
                .unwrap()
                .inode,
            nested
        );
        assert_eq!(read_all(&fs, nested), b"nested\n");
        assert_eq!(read_all(&fs, nested2), b"other\n");
        // readlink goes by the parent descriptor and the own name.
        assert_eq!(
            FileSystem::readlink(&fs, &ctx(), link).unwrap(),
            b"hello.txt"
        );

        // The snapshot form follows the rename too.
        let state = fs.save_state();
        let fs2 = PassthroughFs::new(dir.path().to_path_buf(), false).unwrap();
        fs2.restore_state(&state).unwrap();
        assert_eq!(read_all(&fs2, nested), b"nested\n");
        assert_eq!(read_all(&fs2, nested2), b"other\n");
    }

    #[test]
    fn rename_over_a_known_file_and_exchange_keep_node_ids_with_their_files() {
        let (dir, fs) = scratch();
        std::fs::write(dir.path().join("target"), b"target\n").unwrap();
        let hello = lookup(&fs, b"hello.txt").unwrap().inode;
        let target = lookup(&fs, b"target").unwrap().inode;
        let sub = lookup(&fs, b"sub").unwrap().inode;
        let nested = FileSystem::lookup(&fs, &ctx(), sub, &name(b"nested.txt"))
            .unwrap()
            .inode;

        // Replace: the name now answers with the moved inode, and the
        // replaced one is left to its FORGET without taking the name along.
        FileSystem::rename(
            &fs,
            &ctx(),
            ROOT_ID,
            &name(b"hello.txt"),
            ROOT_ID,
            &name(b"target"),
            0,
        )
        .unwrap();
        assert_eq!(lookup(&fs, b"target").unwrap().inode, hello);
        assert_eq!(read_all(&fs, hello), b"hello share\n");
        FileSystem::forget(&fs, &ctx(), target, 1);
        assert_eq!(lookup(&fs, b"target").unwrap().inode, hello);

        // Exchange a file with a directory: both subtrees swap.
        FileSystem::rename(
            &fs,
            &ctx(),
            ROOT_ID,
            &name(b"target"),
            ROOT_ID,
            &name(b"sub"),
            libc::RENAME_EXCHANGE,
        )
        .unwrap();
        assert_eq!(lookup(&fs, b"sub").unwrap().inode, hello);
        assert_eq!(lookup(&fs, b"target").unwrap().inode, sub);
        assert_eq!(
            FileSystem::lookup(&fs, &ctx(), sub, &name(b"nested.txt"))
                .unwrap()
                .inode,
            nested
        );
        assert_eq!(read_all(&fs, hello), b"hello share\n");
    }

    #[test]
    fn rename_between_two_links_of_one_file_moves_nothing() {
        let (dir, fs) = scratch();
        std::fs::hard_link(dir.path().join("hello.txt"), dir.path().join("twin")).unwrap();
        let hello = lookup(&fs, b"hello.txt").unwrap().inode;
        let twin = lookup(&fs, b"twin").unwrap().inode;
        // rename(2) does nothing when both names are one file.
        FileSystem::rename(
            &fs,
            &ctx(),
            ROOT_ID,
            &name(b"hello.txt"),
            ROOT_ID,
            &name(b"twin"),
            0,
        )
        .unwrap();
        assert!(dir.path().join("hello.txt").exists());
        assert_eq!(lookup(&fs, b"hello.txt").unwrap().inode, hello);
        assert_eq!(lookup(&fs, b"twin").unwrap().inode, twin);
    }

    #[test]
    fn unlink_then_create_at_old_name_keeps_the_open_inode() {
        let (dir, fs) = scratch();
        let held = lookup(&fs, b"hello.txt").unwrap().inode;
        let (handle, _, _) = FileSystem::open(&fs, &ctx(), held, libc::O_RDONLY as u32, 0).unwrap();
        FileSystem::unlink(&fs, &ctx(), ROOT_ID, &name(b"hello.txt")).unwrap();

        let (created, _, _, _) =
            FileSystem::create(&fs, &ctx(), ROOT_ID, &name(b"hello.txt"), create_in()).unwrap();
        std::fs::write(dir.path().join("hello.txt"), b"new").unwrap();

        // Two files, two node ids: the open handle keeps the removed file,
        // and the name is a new inode.
        assert_ne!(created.inode, held);
        let (st, _) = FileSystem::getattr(&fs, &ctx(), held, None).unwrap();
        assert_eq!(st.st_nlink, 0);
        assert_eq!(st.st_size, b"hello share\n".len() as i64);
        assert_eq!(read_all(&fs, created.inode), b"new");
        assert_eq!(lookup(&fs, b"hello.txt").unwrap().inode, created.inode);

        // The removed inode leaves without taking the name's new owner.
        FileSystem::release(&fs, &ctx(), held, 0, handle.unwrap(), false, false, None).unwrap();
        FileSystem::forget(&fs, &ctx(), held, 1);
        assert_eq!(lookup(&fs, b"hello.txt").unwrap().inode, created.inode);
    }

    #[test]
    fn hard_link_keeps_the_held_symlink_after_host_replacement() {
        use std::os::unix::fs::MetadataExt;

        let (dir, fs) = scratch();
        let held = lookup(&fs, b"link").unwrap().inode;
        let original = dir.path().join("link");
        let moved = dir.path().join("moved");
        std::fs::rename(&original, &moved).unwrap();
        std::fs::write(&original, b"replacement").unwrap();

        FileSystem::link(&fs, &ctx(), held, ROOT_ID, &name(b"twin")).unwrap();
        assert_eq!(
            dir.path().join("twin").symlink_metadata().unwrap().ino(),
            moved.symlink_metadata().unwrap().ino()
        );
    }

    #[test]
    fn unlink_of_one_hard_link_then_create_keeps_the_linked_inode() {
        let (_dir, fs) = scratch();
        let held = lookup(&fs, b"hello.txt").unwrap().inode;
        let twin = FileSystem::link(&fs, &ctx(), held, ROOT_ID, &name(b"twin"))
            .unwrap()
            .inode;
        FileSystem::unlink(&fs, &ctx(), ROOT_ID, &name(b"hello.txt")).unwrap();

        let (created, _, _, _) =
            FileSystem::create(&fs, &ctx(), ROOT_ID, &name(b"hello.txt"), create_in()).unwrap();

        // The file lives on through its second link: the node id the guest
        // holds for it still reads the old content.
        assert_ne!(created.inode, held);
        assert_eq!(read_all(&fs, held), b"hello share\n");
        assert_eq!(read_all(&fs, twin), b"hello share\n");
        assert_eq!(read_all(&fs, created.inode), b"");
    }

    #[test]
    fn rmdir_then_mkdir_keeps_the_held_directory() {
        let (dir, fs) = scratch();
        let held = lookup(&fs, b"sub").unwrap().inode;
        let (handle, _) = FileSystem::opendir(&fs, &ctx(), held, libc::O_RDONLY as u32).unwrap();
        let nested = FileSystem::lookup(&fs, &ctx(), held, &name(b"nested.txt"))
            .unwrap()
            .inode;
        FileSystem::unlink(&fs, &ctx(), held, &name(b"nested.txt")).unwrap();
        FileSystem::rmdir(&fs, &ctx(), ROOT_ID, &name(b"sub")).unwrap();

        let made = FileSystem::mkdir(&fs, &ctx(), ROOT_ID, &name(b"sub"), 0o755, 0o022)
            .unwrap()
            .inode;
        std::fs::write(dir.path().join("sub/nested.txt"), b"new").unwrap();

        // Two directories, two node ids: the open handle keeps the removed
        // one, and nothing the guest held below it names the new one's files.
        assert_ne!(made, held);
        let (st, _) = FileSystem::getattr(&fs, &ctx(), held, None).unwrap();
        assert_eq!(st.st_nlink, 0);
        let renested = FileSystem::lookup(&fs, &ctx(), made, &name(b"nested.txt"))
            .unwrap()
            .inode;
        assert_ne!(renested, nested);
        assert_eq!(read_all(&fs, renested), b"new");
        assert_eq!(lookup(&fs, b"sub").unwrap().inode, made);

        FileSystem::releasedir(&fs, &ctx(), held, 0, handle.unwrap()).unwrap();
        FileSystem::forget(&fs, &ctx(), held, 1);
        assert_eq!(lookup(&fs, b"sub").unwrap().inode, made);
    }

    /// The umask of this process, from `/proc/self/status`.
    fn process_umask() -> u32 {
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let line = status
            .lines()
            .find_map(|line| line.strip_prefix("Umask:"))
            .expect("the kernel reports the umask");
        u32::from_str_radix(line.trim(), 8).unwrap()
    }

    #[test]
    fn write_only_handle_under_writeback_serves_reads() {
        let (dir, _) = scratch();
        let fs = restored_writeback(&dir);
        let ino = lookup(&fs, b"hello.txt").unwrap().inode;
        // With the writeback cache the guest fills a page before it writes
        // part of it, through the handle of the file being written.
        for flags in [libc::O_WRONLY, libc::O_WRONLY | libc::O_APPEND] {
            let (handle, _, _) = FileSystem::open(&fs, &ctx(), ino, flags as u32, 0).unwrap();
            let handle = handle.unwrap();
            let mut served = Vec::new();
            let read = FileSystem::read(
                &fs,
                &ctx(),
                ino,
                handle,
                &mut SinkWriter(&mut served),
                64,
                0,
                None,
                0,
            );
            let n = read.unwrap_or_else(|e| panic!("READ on a write-only handle: {e}"));
            assert_eq!(&served[..n], b"hello share\n");
            FileSystem::release(&fs, &ctx(), ino, 0, handle, false, false, None).unwrap();
        }
        // A file created write-only is read through its handle as well.
        let (entry, handle, _, _) = FileSystem::create(
            &fs,
            &ctx(),
            ROOT_ID,
            &name(b"made.txt"),
            CreateIn {
                flags: libc::O_WRONLY as u32,
                mode: 0o200,
                fuse_flags: 0,
                umask: 0,
            },
        )
        .unwrap();
        let mut served = Vec::new();
        let read = FileSystem::read(
            &fs,
            &ctx(),
            entry.inode,
            handle.unwrap(),
            &mut SinkWriter(&mut served),
            64,
            0,
            None,
            0,
        );
        assert_eq!(read.map_err(|e| e.raw_os_error()), Ok(0));
    }

    #[test]
    fn a_tree_larger_than_the_inode_table_can_be_walked() {
        const FILES: usize = 40;
        const { assert!(FILES > SESSION_LIMIT) };
        let (dir, fs) = scratch();
        let mut inodes = Vec::new();
        for n in 0..FILES {
            let file = format!("f{n:02}");
            std::fs::write(dir.path().join(&file), file.as_bytes()).unwrap();
            // No FORGET: the guest keeps every inode in its own caches.
            let entry = lookup(&fs, file.as_bytes())
                .unwrap_or_else(|e| panic!("lookup of file {n} of {FILES}: {e}"));
            inodes.push(entry.inode);
        }
        // The descriptors stay bounded while the guest holds more inodes.
        assert!(fs.inner.lock().inodes.len() <= SESSION_LIMIT);
        // Every inode the guest holds still answers, the first one too.
        for (n, ino) in inodes.iter().enumerate() {
            let (st, _) = FileSystem::getattr(&fs, &ctx(), *ino, None)
                .unwrap_or_else(|e| panic!("getattr of file {n}: {e}"));
            assert_eq!(st.st_ino, *ino);
            assert_eq!(st.st_size, 3);
        }
        assert_eq!(read_all(&fs, inodes[0]), b"f00");
        // A repeat lookup gives the node id the guest already has.
        assert_eq!(lookup(&fs, b"f00").unwrap().inode, inodes[0]);
        assert!(fs.inner.lock().inodes.len() <= SESSION_LIMIT);
    }

    #[test]
    fn created_nodes_keep_the_mode_the_guest_sent() {
        if process_umask() == 0 {
            // Nothing to prove: no host umask to apply a second time.
            return;
        }
        let (_dir, fs) = scratch();
        // The guest kernel applied the guest's umask already (the server
        // does not negotiate DONT_MASK), so `mode` is final.
        let (entry, _, _, _) = FileSystem::create(
            &fs,
            &ctx(),
            ROOT_ID,
            &name(b"shared.txt"),
            CreateIn {
                flags: libc::O_RDWR as u32,
                mode: 0o666,
                fuse_flags: 0,
                umask: 0,
            },
        )
        .unwrap();
        assert_eq!(entry.attr.st_mode & 0o7777, 0o666);
        let made = FileSystem::mkdir(&fs, &ctx(), ROOT_ID, &name(b"shared"), 0o777, 0).unwrap();
        assert_eq!(made.attr.st_mode & 0o7777, 0o777);
        let node = FileSystem::mknod(
            &fs,
            &ctx(),
            ROOT_ID,
            &name(b"node"),
            libc::S_IFREG | 0o666,
            0,
            0,
        )
        .unwrap();
        assert_eq!(node.attr.st_mode & 0o7777, 0o666);
        // The umask of the process, and of this thread, is as it was.
        let probe = tempfile::tempdir().unwrap();
        std::fs::write(probe.path().join("probe"), []).unwrap();
        let mode = std::fs::metadata(probe.path().join("probe"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o666 & !process_umask());
    }
}
