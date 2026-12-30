//! The share on a FUSE mount of another program, as the files of a vmlab client
//! are on its server. The mount here hides what its link says, gets writes late
//! and tells of a lost one at `close`. The tests say so and end when this machine
//! has no `/dev/fuse` or no `fusermount3`.

use std::ffi::OsStr;
use std::io;
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use fuser::{
    Errno, FileAttr, FileHandle, FileType, Filesystem, FopenFlags, Generation, INodeNo, LockOwner,
    OpenFlags, ReplyAttr, ReplyData, ReplyEmpty, ReplyEntry, ReplyOpen, ReplyWrite, ReplyXattr,
    Request, WriteFlags,
};
use parking_lot::Mutex;

use super::fuse::abi::fuse_abi::ROOT_ID;
use super::fuse::filesystem::{Context, FileSystem};
use super::passthrough::PassthroughFs;
use super::passthrough::tests::{SinkWriter, SliceReader};

const LINK: u64 = 2;
const FILE: u64 = 3;
const TARGET: &[u8] = b"../some where/else";

#[derive(Default)]
struct Seen {
    content: Vec<u8>,
    /// Whether each write was an append.
    writes: Vec<bool>,
    flushes: usize,
    /// The next `close` reports this write as lost.
    is_lost: bool,
}

struct Mount(Arc<Mutex<Seen>>);

impl Mount {
    fn attributes(&self, node: u64) -> FileAttr {
        let (kind, size) = match node {
            LINK => (FileType::Symlink, TARGET.len() as u64),
            FILE => (FileType::RegularFile, self.0.lock().content.len() as u64),
            _ => (FileType::Directory, 0),
        };
        FileAttr {
            ino: INodeNo(node),
            size,
            blocks: 0,
            atime: UNIX_EPOCH,
            mtime: UNIX_EPOCH,
            ctime: UNIX_EPOCH,
            crtime: UNIX_EPOCH,
            kind,
            perm: 0o700,
            nlink: 1,
            uid: nix::unistd::geteuid().as_raw(),
            gid: nix::unistd::getegid().as_raw(),
            rdev: 0,
            blksize: 4096,
            flags: 0,
        }
    }
}

impl Filesystem for Mount {
    fn lookup(&self, _: &Request, _: INodeNo, name: &OsStr, reply: ReplyEntry) {
        let node = match name.to_str() {
            Some("link") => LINK,
            Some("file") => FILE,
            _ => return reply.error(Errno::ENOENT),
        };
        reply.entry(&Duration::ZERO, &self.attributes(node), Generation(0));
    }

    fn getattr(&self, _: &Request, node: INodeNo, _: Option<FileHandle>, reply: ReplyAttr) {
        reply.attr(&Duration::ZERO, &self.attributes(node.0));
    }

    fn readlink(&self, _: &Request, _: INodeNo, reply: ReplyData) {
        reply.error(Errno::ELOOP);
    }

    fn getxattr(&self, _: &Request, node: INodeNo, name: &OsStr, size: u32, reply: ReplyXattr) {
        match (node.0, name.to_str(), size) {
            (LINK, Some("system.vmlab_link"), 0) => reply.size(TARGET.len() as u32),
            (LINK, Some("system.vmlab_link"), _) => reply.data(TARGET),
            _ => reply.error(Errno::ENODATA),
        }
    }

    fn open(&self, _: &Request, _: INodeNo, _: OpenFlags, _: bool, reply: ReplyOpen) {
        reply.opened(FileHandle(1), FopenFlags::empty());
    }

    fn read(
        &self,
        _: &Request,
        _: INodeNo,
        _: FileHandle,
        offset: u64,
        size: u32,
        _: OpenFlags,
        _: Option<LockOwner>,
        reply: ReplyData,
    ) {
        let seen = self.0.lock();
        let start = (offset as usize).min(seen.content.len());
        let end = (start + size as usize).min(seen.content.len());
        reply.data(&seen.content[start..end]);
    }

    fn write(
        &self,
        _: &Request,
        _: INodeNo,
        _: FileHandle,
        offset: u64,
        content: &[u8],
        _: WriteFlags,
        flags: OpenFlags,
        _: Option<LockOwner>,
        reply: ReplyWrite,
    ) {
        let mut seen = self.0.lock();
        let is_append = flags.0 & libc::O_APPEND != 0;
        seen.writes.push(is_append);
        let start = match is_append {
            true => seen.content.len(),
            false => offset as usize,
        };
        let end = start + content.len();
        if seen.content.len() < end {
            seen.content.resize(end, 0);
        }
        seen.content[start..end].copy_from_slice(content);
        reply.written(content.len() as u32);
    }

    fn flush(&self, _: &Request, _: INodeNo, _: FileHandle, _: LockOwner, reply: ReplyEmpty) {
        let mut seen = self.0.lock();
        seen.flushes += 1;
        match std::mem::take(&mut seen.is_lost) {
            true => reply.error(Errno::EIO),
            false => reply.ok(),
        }
    }
}

/// A share on such a mount. The mount goes with the last value.
struct Share {
    fs: PassthroughFs,
    seen: Arc<Mutex<Seen>>,
    _session: fuser::BackgroundSession,
    _folder: tempfile::TempDir,
}

impl Share {
    fn new() -> Option<Self> {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let has_program =
            std::env::split_paths(&path).any(|folder| folder.join("fusermount3").is_file());
        if !has_program || !std::path::Path::new("/dev/fuse").exists() {
            eprintln!("skipped: this machine has no /dev/fuse or no fusermount3");
            return None;
        }
        let folder = tempfile::tempdir().unwrap();
        let seen = Arc::new(Mutex::new(Seen::default()));
        let session = fuser::Session::new(
            Mount(seen.clone()),
            folder.path(),
            &fuser::Config::default(),
        )
        .and_then(fuser::Session::spawn)
        .unwrap();
        Some(Self {
            fs: PassthroughFs::new(folder.path().to_path_buf(), false).unwrap(),
            seen,
            _session: session,
            _folder: folder,
        })
    }

    fn node(&self, name: &std::ffi::CStr) -> u64 {
        let context = Context::default();
        self.fs.lookup(&context, ROOT_ID, name).unwrap().inode
    }

    fn open(&self, flags: i32) -> (u64, u64) {
        let node = self.node(c"file");
        let opened = self.fs.open(&Context::default(), node, flags as u32, 0);
        (node, opened.unwrap().0.unwrap())
    }

    fn write(&self, (node, handle): (u64, u64), text: &[u8], offset: u64, flags: i32) {
        let written = self.fs.write(
            &Context::default(),
            node,
            handle,
            &mut SliceReader(text),
            text.len() as u32,
            offset,
            None,
            false,
            flags as u32,
            0,
        );
        assert_eq!(written.unwrap(), text.len());
    }

    fn close(&self, (node, handle): (u64, u64)) -> io::Result<()> {
        self.fs.flush(&Context::default(), node, handle, 0)
    }
}

#[test]
fn the_guest_gets_what_a_hidden_link_says() {
    let Some(share) = Share::new() else { return };
    let link = share.node(c"link");
    let context = Context::default();
    let target = FileSystem::readlink(&share.fs, &context, link).unwrap();
    assert_eq!(target, TARGET);
}

#[test]
fn only_a_close_waits_for_the_writes_and_it_tells_of_a_lost_one() {
    let Some(share) = Share::new() else { return };
    let file = share.open(libc::O_RDWR);
    for (offset, text) in [(0, b"one "), (4, b"two "), (8, b"six ")] {
        share.write(file, text, offset, 0);
    }
    let mut read = Vec::new();
    let context = Context::default();
    let (node, handle) = file;
    let mut sink = SinkWriter(&mut read);
    let count = share
        .fs
        .read(&context, node, handle, &mut sink, 12, 0, None, 0);
    assert_eq!(count.unwrap(), 12);
    assert_eq!(read, b"one two six ");
    share.fs.getattr(&context, node, Some(handle)).unwrap();
    // Each of these would wait for all writes that are on the way.
    assert_eq!(share.seen.lock().flushes, 0);
    share.close(file).unwrap();
    assert_eq!(share.seen.lock().flushes, 1);

    share.write(file, b"lost", 0, 0);
    share.seen.lock().is_lost = true;
    let error = share.close(file).unwrap_err();
    assert_eq!(error.raw_os_error(), Some(libc::EIO));
    share.close(file).unwrap();
    // The close of a file that nobody could write has nothing to say.
    let before = share.seen.lock().flushes;
    let reader = share.open(libc::O_RDONLY);
    share.close(reader).unwrap();
    assert_eq!(share.seen.lock().flushes, before);
}

#[test]
fn an_append_is_one_for_the_mount_too() {
    let Some(share) = Share::new() else { return };
    let file = share.open(libc::O_WRONLY | libc::O_APPEND);
    share.write(file, b"first ", 0, libc::O_APPEND);
    // Another program makes it longer, and the guest does not know yet.
    share.seen.lock().content.extend_from_slice(b"other ");
    share.write(file, b"last", 6, libc::O_APPEND);
    // A page of a mapped file has its own place.
    share.write(file, b"F", 0, 0);
    let seen = share.seen.lock();
    assert_eq!(seen.content, b"First other last");
    assert_eq!(seen.writes, [true, true, false]);
}
