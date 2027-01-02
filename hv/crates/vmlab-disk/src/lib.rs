//! The disk-format seam (D8) and its implementations.
//!
//! Everything above this crate talks to [`DiskImage`]; qcow2 is one
//! implementation and must not leak past it, so a purpose-built format can
//! replace it later. Snapshots are an operation of the format (D14): disk state
//! is a format-level snapshot, and RAM plus device state ride the snapshot's
//! vmstate area, opaque to this crate.
//!
//! The vmstate protocol mirrors qcow2's: before creating a snapshot the caller
//! streams the state into the image's vmstate area with
//! [`DiskImage::write_vmstate`], then calls [`DiskImage::snapshot_create`] with
//! the number of bytes written. After [`DiskImage::snapshot_apply`] the caller
//! reads it back with [`DiskImage::read_vmstate`]. A caller that must check
//! the state before it switches the disk reads it in place with
//! [`DiskImage::read_snapshot_vmstate`].

use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::sync::Arc;

pub mod ops;
pub mod qcow2;
pub mod raw;
pub mod shared;

pub type Result<T> = std::result::Result<T, Error>;

// Lock the open file description so aliases conflict. Unlock explicitly
// after the last write: a sync job or a forked child may still hold a copy.
fn lock_writer(file: &File, path: &Path) -> std::io::Result<()> {
    file.try_lock().map_err(|err| match err {
        std::fs::TryLockError::WouldBlock => std::io::Error::new(
            std::io::ErrorKind::WouldBlock,
            format!("{} is already open for writing", path.display()),
        ),
        std::fs::TryLockError::Error(e) => e,
    })
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("not a {format} image: {reason}")]
    Format {
        format: &'static str,
        reason: String,
    },
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("snapshot not found: {0}")]
    SnapshotNotFound(String),
    #[error("image is read-only")]
    ReadOnly,
    /// An image of a shared template store breaks its rules ([`shared`]).
    #[error("{0}")]
    Refused(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Raw,
    Qcow2,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotInfo {
    pub id: String,
    pub name: String,
    /// Bytes of vmstate recorded with the snapshot; 0 for a disk-only snapshot.
    pub vm_state_size: u64,
    /// Seconds since the Unix epoch.
    pub date_sec: u64,
    pub date_nsec: u32,
    /// Guest run time at capture, nanoseconds.
    pub vm_clock_nsec: u64,
}

/// Destination of a disk read. Implementations append exactly the requested
/// bytes or return an error. Guest-memory targets can read files directly
/// without creating Rust slices over memory another vCPU can modify.
pub trait ReadTarget {
    fn write_all(&mut self, bytes: &[u8]) -> Result<()>;

    fn zero(&mut self, mut len: usize) -> Result<()> {
        let zeros = [0; 65536];
        while len != 0 {
            let count = len.min(zeros.len());
            self.write_all(&zeros[..count])?;
            len -= count;
        }
        Ok(())
    }

    fn read_file(&mut self, file: &File, mut offset: u64, mut len: usize) -> Result<()> {
        let mut scratch = [0; 65536];
        while len != 0 {
            let count = len.min(scratch.len());
            file.read_exact_at(&mut scratch[..count], offset)?;
            self.write_all(&scratch[..count])?;
            offset += count as u64;
            len -= count;
        }
        Ok(())
    }
}

pub(crate) fn check_read(offset: u64, len: usize, size: u64) -> Result<()> {
    if offset
        .checked_add(len as u64)
        .is_some_and(|end| end <= size)
    {
        Ok(())
    } else {
        Err(Error::Unsupported("disk read is out of range".into()))
    }
}

/// A sync of an image file that a flush in steps hands its caller: the
/// caller runs it off the thread that owns the image, where it may take as
/// long as the host's storage takes (card #1625).
pub struct SyncJob(Box<dyn FnOnce() -> std::io::Result<()> + Send>);

impl SyncJob {
    /// Make every write to `file` durable, with what reads it back: its
    /// data and its length (`fdatasync`, as QEMU syncs an image). `file` is
    /// a second handle on the image's file: a sync covers the file,
    /// whichever handle wrote.
    pub fn file(file: File) -> Self {
        Self(Box::new(move || file.sync_data()))
    }

    /// A job that runs `sync`, for a test disk that holds its sync.
    pub fn new(sync: impl FnOnce() -> std::io::Result<()> + Send + 'static) -> Self {
        Self(Box::new(sync))
    }

    pub fn run(self) -> std::io::Result<()> {
        (self.0)()
    }
}

impl std::fmt::Debug for SyncJob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SyncJob")
    }
}

type SyncFile = dyn Fn(&File) -> std::io::Result<()> + Send + Sync;

/// How the syncs of an open image are made: those of a flush, and those
/// that an image makes by itself to keep its metadata in order.
#[derive(Clone)]
pub struct Syncs {
    host: Arc<SyncFile>,
    skipped: bool,
}

impl Default for Syncs {
    /// Data and length are on the storage of the host when a sync ends
    /// (`fdatasync`, as QEMU syncs an image).
    fn default() -> Self {
        Self::by(|file| file.sync_data())
    }
}

impl Syncs {
    /// `host` makes each sync, for a test that holds or counts them.
    pub fn by(host: impl Fn(&File) -> std::io::Result<()> + Send + Sync + 'static) -> Self {
        Self {
            host: Arc::new(host),
            skipped: false,
        }
    }

    /// No sync is made while the image is open: a write is over when the
    /// kernel of the host has it. A crash of the host can then leave an
    /// image that nothing can use. Only for an image whose maker syncs it
    /// after it is closed and throws it away on any failure (phase
    /// macos-m1, TB7).
    pub fn left_to_the_maker(self) -> Self {
        Self {
            skipped: true,
            ..self
        }
    }

    fn run(&self, file: &File) -> std::io::Result<()> {
        match self.skipped {
            true => Ok(()),
            false => (self.host)(file),
        }
    }
}

/// Writes to an image beside its owner ([`DiskImage::writer`]).
pub struct ImageWriter(Box<WriteAt>);

type WriteAt = dyn FnMut(u64, &[u8]) -> std::io::Result<()> + Send;

impl ImageWriter {
    /// A writer that calls `write` with the offset and the bytes.
    pub fn new(write: impl FnMut(u64, &[u8]) -> std::io::Result<()> + Send + 'static) -> Self {
        Self(Box::new(write))
    }

    pub fn write_at(&mut self, offset: u64, bytes: &[u8]) -> std::io::Result<()> {
        (self.0)(offset, bytes)
    }
}

/// What a flush in steps needs next ([`DiskImage::flush_start`]).
#[derive(Debug)]
pub enum FlushStep {
    /// Run this sync, then call [`DiskImage::flush_continue`].
    Sync(SyncJob),
    /// The flush is complete: every write before `flush_start` is durable.
    Done,
}

/// One open disk image. Offsets are guest-visible byte offsets.
pub trait DiskImage: Send {
    /// Guest-visible size in bytes.
    fn size(&self) -> u64;
    fn read_only(&self) -> bool;
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<()>;
    /// Read `len` bytes into a target, preserving backing and zero semantics.
    /// An error can leave part of the target written, as with `read_at`.
    fn read_into(
        &mut self,
        mut offset: u64,
        mut len: usize,
        target: &mut dyn ReadTarget,
    ) -> Result<()> {
        check_read(offset, len, self.size())?;
        let mut scratch = [0; 65536];
        while len != 0 {
            let count = len.min(scratch.len());
            self.read_at(offset, &mut scratch[..count])?;
            target.write_all(&scratch[..count])?;
            offset += count as u64;
            len -= count;
        }
        Ok(())
    }
    fn write_at(&mut self, offset: u64, buf: &[u8]) -> Result<()>;
    /// Write zeros that mask any backing data, using sparse mappings where possible.
    fn write_zeroes_at(&mut self, mut offset: u64, mut len: u64) -> Result<()> {
        if offset > self.size() || len > self.size() - offset {
            return Err(Error::Unsupported("zero write beyond end of image".into()));
        }
        let zeros = [0; 65536];
        while len != 0 {
            let n = len.min(zeros.len() as u64);
            self.write_at(offset, &zeros[..n as usize])?;
            offset += n;
            len -= n;
        }
        Ok(())
    }
    fn flush(&mut self) -> Result<()>;
    /// Start a flush that the caller completes in steps: what [`flush`]
    /// does, with each sync of the image file handed to the caller as a
    /// [`FlushStep::Sync`], which it may run without the image. Between the
    /// steps the image serves reads, and nothing else changes it: no flush or
    /// snapshot until [`FlushStep::Done`], and no write or discard but
    /// through a [`DiskImage::writer`]. A read may
    /// write metadata that a cache evicts, and the steps make that durable
    /// too. A start abandons a flush in steps that did not finish. An error
    /// ends the flush. The default is the whole [`flush`] at once.
    ///
    /// [`flush`]: DiskImage::flush
    fn flush_start(&mut self) -> Result<FlushStep> {
        self.flush().map(|()| FlushStep::Done)
    }
    /// The step after a [`FlushStep::Sync`] that ran without an error.
    fn flush_continue(&mut self) -> Result<FlushStep> {
        Ok(FlushStep::Done)
    }
    /// A second way to write to the image, for a thread that does not hold
    /// it (card #2996): beside any other call, and between the steps of a
    /// flush too ([`flush_start`]). `None` where a write changes more than
    /// the bytes of the disk, as the tables of a qcow2 image. A flush covers
    /// the writes that returned before its start.
    ///
    /// [`flush_start`]: DiskImage::flush_start
    fn writer(&self) -> Result<Option<ImageWriter>> {
        Ok(None)
    }
    /// Hint that a range is unused. Implementations may ignore it.
    fn discard(&mut self, offset: u64, len: u64) -> Result<()>;

    fn snapshots(&self) -> Result<Vec<SnapshotInfo>>;
    /// Record the current disk state as `name`. `vm_state_size` is the number
    /// of vmstate bytes written since the last snapshot operation, 0 for none.
    fn snapshot_create(&mut self, name: &str, vm_state_size: u64, vm_clock_nsec: u64)
    -> Result<()>;
    /// Revert the disk to `name`. Its vmstate becomes readable.
    fn snapshot_apply(&mut self, name: &str) -> Result<SnapshotInfo>;
    fn snapshot_delete(&mut self, name: &str) -> Result<()>;
    fn write_vmstate(&mut self, offset: u64, buf: &[u8]) -> Result<()>;
    /// Release the active vmstate clusters covering the attempted stream.
    fn discard_vmstate(&mut self, _len: u64) -> Result<()> {
        Err(Error::Unsupported("vmstate discard is unavailable".into()))
    }
    fn read_vmstate(&mut self, offset: u64, buf: &mut [u8]) -> Result<()>;
    /// Read the vmstate that snapshot `name` holds, without applying it.
    /// The active view, the image file and the snapshot are unchanged.
    fn read_snapshot_vmstate(&mut self, _name: &str, _offset: u64, _buf: &mut [u8]) -> Result<()> {
        Err(Error::Unsupported(
            "reading a snapshot's vmstate in place is unavailable".into(),
        ))
    }
}

/// Open an image, following its backing chain.
pub fn open(path: &Path, format: Format, read_only: bool) -> Result<Box<dyn DiskImage>> {
    open_with(path, format, read_only, Syncs::default())
}

/// [`open`], with the syncs of the image made by `syncs`.
pub fn open_with(
    path: &Path,
    format: Format,
    read_only: bool,
    syncs: Syncs,
) -> Result<Box<dyn DiskImage>> {
    match format {
        Format::Raw => {
            let mut image = raw::RawImage::open(path, read_only)?;
            image.syncs = syncs;
            Ok(Box::new(image))
        }
        Format::Qcow2 => {
            let mut image = qcow2::Qcow2Image::open(path, read_only)?;
            image.syncs = syncs;
            Ok(Box::new(image))
        }
    }
}
