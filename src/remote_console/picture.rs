//! Pictures in blocks: the server finds the blocks that changed since the last
//! picture that it sent, and the client puts them into its copy (V1). Both copies are
//! the same after each picture.

use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt as _;
use std::sync::{Mutex, PoisonError};

use vmlab_hv_display::{FrameFlags, Rect};

use super::message::{FromServer, Packer, Unpacker, bad, blocks};

/// The sides of a block, in pixels.
pub const BLOCK: u32 = 64;
/// A pixel is `B G R x`, as in the display protocol.
const PIXEL: usize = 4;
pub const BLOCK_BYTES: usize = (BLOCK * BLOCK) as usize * PIXEL;

/// The limits of the display protocol.
const MAX_SIDE: u32 = 16384;
const MAX_BYTES: usize = 256 << 20;

/// Threads that pack or unpack one picture.
const WORKERS: usize = 4;
/// Below this many blocks a second thread costs more than it saves.
const FEW: usize = 32;

/// The size of a picture that is possible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    width: u32,
    height: u32,
}

impl Size {
    pub fn new(width: u32, height: u32) -> Option<Self> {
        let sides = 1..=MAX_SIDE;
        let size = Self { width, height };
        (sides.contains(&width) && sides.contains(&height) && size.bytes() <= MAX_BYTES)
            .then_some(size)
    }

    pub fn width(self) -> u32 {
        self.width
    }

    pub fn height(self) -> u32 {
        self.height
    }

    /// The bytes of one row of pixels.
    pub fn stride(self) -> usize {
        self.width as usize * PIXEL
    }

    pub fn bytes(self) -> usize {
        self.stride() * self.height as usize
    }

    pub fn columns(self) -> u32 {
        self.width.div_ceil(BLOCK)
    }

    pub fn rows(self) -> u32 {
        self.height.div_ceil(BLOCK)
    }

    /// Where this block is. The last ones of a row and of a column can be smaller.
    pub fn place(self, column: u32, row: u32) -> Option<Place> {
        (column < self.columns() && row < self.rows()).then(|| Place {
            column,
            row,
            width: BLOCK.min(self.width - column * BLOCK),
            height: BLOCK.min(self.height - row * BLOCK),
        })
    }
}

/// The place of one block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub column: u32,
    pub row: u32,
    width: u32,
    height: u32,
}

impl Place {
    fn row_bytes(self) -> usize {
        self.width as usize * PIXEL
    }

    pub fn bytes(self) -> usize {
        self.row_bytes() * self.height as usize
    }

    /// Where its first pixel is in a row of the picture.
    fn offset(self) -> usize {
        (self.column * BLOCK) as usize * PIXEL
    }
}

/// A mark for each block of a picture.
#[derive(Debug, Clone)]
pub struct Marks {
    size: Size,
    marks: Vec<bool>,
}

impl Marks {
    pub fn new(size: Size, all: bool) -> Self {
        let count = size.columns() as usize * size.rows() as usize;
        Self {
            size,
            marks: vec![all; count],
        }
    }

    pub fn size(&self) -> Size {
        self.size
    }

    fn count(&self) -> usize {
        self.marks.iter().filter(|mark| **mark).count()
    }

    pub fn set(&mut self, column: u32, row: u32) {
        self.marks[(row * self.size.columns() + column) as usize] = true;
    }

    pub fn clear(&mut self) {
        self.marks.fill(false);
    }

    /// Marks each block that this touches. What is outside of the picture has none.
    pub fn add(&mut self, rect: Rect) {
        let right = rect.x.saturating_add(rect.width).min(self.size.width);
        let bottom = rect.y.saturating_add(rect.height).min(self.size.height);
        if rect.x >= right || rect.y >= bottom {
            return;
        }
        let columns = self.size.columns() as usize;
        let (first, last) = (rect.x / BLOCK, (right - 1) / BLOCK);
        for row in rect.y / BLOCK..=(bottom - 1) / BLOCK {
            let start = row as usize * columns;
            self.marks[start + first as usize..=start + last as usize].fill(true);
        }
    }

    pub fn merge(&mut self, other: &Marks) {
        for (mark, other) in self.marks.iter_mut().zip(&other.marks) {
            *mark |= other;
        }
    }

    /// The marks of each row of blocks that has one.
    fn rows(&self) -> impl Iterator<Item = (u32, &[bool])> {
        let rows = self.marks.chunks(self.size.columns() as usize);
        (0..).zip(rows).filter(|(_, marks)| marks.contains(&true))
    }

    /// The marked areas, with blocks beside each other as one.
    pub fn areas(&self) -> Vec<Rect> {
        let mut areas = Vec::new();
        for (row, marks) in self.rows() {
            let mut column = 0;
            for run in marks.chunk_by(|a, b| a == b) {
                let next = column + run.len() as u32;
                if run[0] {
                    let (x, y) = (column * BLOCK, row * BLOCK);
                    areas.push(Rect {
                        x,
                        y,
                        width: (next * BLOCK).min(self.size.width) - x,
                        height: BLOCK.min(self.size.height - y),
                    });
                }
                column = next;
            }
        }
        areas
    }

    /// For each row of blocks one piece of the picture that has all marked ones, as
    /// the row, its first byte in a row of pixels and the byte after its last.
    fn pieces(&self) -> impl Iterator<Item = (u32, std::ops::Range<usize>)> {
        self.rows().map(|(row, marks)| {
            let first = marks.iter().position(|mark| *mark).unwrap_or(0);
            let end = marks.iter().rposition(|mark| *mark).unwrap_or(0) + 1;
            let block = BLOCK as usize * PIXEL;
            (row, first * block..(end * block).min(self.size.stride()))
        })
    }
}

/// Pixels of a picture that can be read in pieces.
pub trait Pixels: Sync {
    fn read(&self, offset: usize, to: &mut [u8]) -> io::Result<()>;
}

impl Pixels for File {
    fn read(&self, offset: usize, to: &mut [u8]) -> io::Result<()> {
        self.read_exact_at(to, offset as u64)
    }
}

impl Pixels for [u8] {
    fn read(&self, offset: usize, to: &mut [u8]) -> io::Result<()> {
        let from = self.get(offset..offset + to.len());
        to.copy_from_slice(from.ok_or(io::ErrorKind::UnexpectedEof)?);
        Ok(())
    }
}

/// The pixels, one row after the other without a gap. It starts black.
struct Picture {
    size: Size,
    pixels: Vec<u8>,
}

impl Picture {
    fn new(size: Size) -> Self {
        Self {
            size,
            pixels: vec![0; size.bytes()],
        }
    }
}

/// How many threads are worth it for so many blocks.
fn threads(blocks: usize) -> usize {
    match blocks {
        ..FEW => 1,
        _ => std::thread::available_parallelism().map_or(1, |count| count.get().min(WORKERS)),
    }
}

/// Lets each worker work on a thread of its own, and the first one on this thread.
fn spread<W: Send, T: Send>(
    workers: &mut [W],
    work: impl Fn(&mut W) -> io::Result<T> + Sync,
) -> io::Result<Vec<T>> {
    let Some((own, others)) = workers.split_first_mut() else {
        return Ok(Vec::new());
    };
    let work = &work;
    std::thread::scope(|scope| {
        let others: Vec<_> = others
            .iter_mut()
            .map(|worker| scope.spawn(move || work(worker)))
            .collect();
        let own = work(own);
        let others = others.into_iter().map(|other| {
            let end = other.join();
            end.map_err(|_| io::Error::other("a thread for a picture failed"))?
        });
        std::iter::once(own).chain(others).collect()
    })
}

/// The side of the server: it has the picture that the client has.
#[derive(Default)]
pub struct Sender {
    client: Option<Picture>,
    flags: FrameFlags,
    workers: Vec<Worker>,
}

struct Worker {
    packer: Packer,
    band: Vec<u8>,
    block: Vec<u8>,
}

/// One row of blocks of the picture that the client has.
struct Band<'a> {
    row: u32,
    marks: &'a [bool],
    client: &'a mut [u8],
}

impl Sender {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sends what is different in this picture. Only marked blocks are looked at, and
    /// all of them when the size is a new one. `stride` is how many bytes there are
    /// from one row of `pixels` to the next one. The result says if there was
    /// something to send, and then the client has a new picture.
    pub fn send(
        &mut self,
        marks: &Marks,
        pixels: &(impl Pixels + ?Sized),
        stride: usize,
        flags: FrameFlags,
        send: impl Fn(Vec<u8>) -> io::Result<()> + Sync,
    ) -> io::Result<bool> {
        let size = marks.size();
        let is_new = self.client.as_ref().is_none_or(|last| last.size != size);
        let all;
        let marks = if is_new {
            send(FromServer::Size(size).encode())?;
            self.client = Some(Picture::new(size));
            all = Marks::new(size, true);
            &all
        } else {
            marks
        };
        let client = self.client.as_mut().expect("it was just made");
        let count = threads(marks.count());
        while self.workers.len() < count {
            self.workers.push(Worker {
                packer: Packer::new()?,
                band: Vec::new(),
                block: Vec::with_capacity(BLOCK_BYTES),
            });
        }
        let mut bands = client.pixels.chunks_mut(size.stride() * BLOCK as usize);
        let mut before = 0;
        let bands = marks.rows().map(|(row, marks)| {
            let skipped = row as usize - before;
            before = row as usize + 1;
            Band {
                row,
                marks,
                client: bands.nth(skipped).expect("a mark is inside of the picture"),
            }
        });
        // Each worker takes the next band when it is done with one, so the blocks of
        // each worker are in their order.
        let bands = Mutex::new(bands);
        let next = || bands.lock().unwrap_or_else(PoisonError::into_inner).next();
        let work = |worker: &mut Worker| {
            let mut changed = false;
            while let Some(band) = next() {
                changed |= worker.band(size, band, pixels, stride, &send)?;
            }
            if let Some(message) = worker.packer.finish() {
                send(message)?;
            }
            io::Result::Ok(changed)
        };
        let changed = spread(&mut self.workers[..count], work)?.contains(&true);
        let is_picture = is_new || changed || self.flags != flags;
        if is_picture {
            send(FromServer::End { flags }.encode())?;
            self.flags = flags;
        }
        Ok(is_picture)
    }
}

impl Worker {
    fn band(
        &mut self,
        size: Size,
        band: Band<'_>,
        pixels: &(impl Pixels + ?Sized),
        stride: usize,
        send: &impl Fn(Vec<u8>) -> io::Result<()>,
    ) -> io::Result<bool> {
        let places = (0..)
            .zip(band.marks)
            .filter(|(_, mark)| **mark)
            .filter_map(|(column, _)| size.place(column, band.row));
        let (Some(first), Some(last)) = (places.clone().next(), places.clone().last()) else {
            return Ok(false);
        };
        // One read for all of them, with what is between them.
        let start = first.offset();
        let height = first.height as usize;
        let len = stride * (height - 1) + last.offset() + last.row_bytes() - start;
        self.band.resize(len, 0);
        let offset = stride * (band.row * BLOCK) as usize + start;
        pixels.read(offset, &mut self.band)?;
        let mut changed = false;
        for place in places {
            let new = |y: usize| {
                let at = y * stride + place.offset() - start;
                &self.band[at..at + place.row_bytes()]
            };
            let old = |y: usize| {
                let at = y * size.stride() + place.offset();
                at..at + place.row_bytes()
            };
            if (0..height).all(|y| *new(y) == band.client[old(y)]) {
                continue;
            }
            changed = true;
            self.block.clear();
            for y in 0..height {
                self.block.extend_from_slice(new(y));
                band.client[old(y)].copy_from_slice(new(y));
            }
            if let Some(message) = self.packer.add(place.column, place.row, &self.block)? {
                send(message)?;
            }
        }
        Ok(changed)
    }
}

/// The side of the client: it puts the blocks together.
pub struct Receiver {
    picture: Option<Picture>,
    unpackers: Vec<Unpacker>,
    changed: Marks,
    is_new: bool,
}

/// A picture that is complete.
pub struct Complete<'a> {
    pub flags: FrameFlags,
    /// The size is another one than that of the last picture.
    pub is_new: bool,
    /// The blocks that came since the last picture.
    pub changed: Marks,
    pixels: &'a [u8],
}

impl Receiver {
    pub fn new() -> io::Result<Self> {
        let none = Size::new(1, 1).expect("it is a possible size");
        Ok(Self {
            picture: None,
            unpackers: vec![Unpacker::new()?],
            changed: Marks::new(none, false),
            is_new: false,
        })
    }

    /// Takes one message. It gives a picture when the message was the last one of it.
    pub fn take(&mut self, message: &[u8]) -> io::Result<Option<Complete<'_>>> {
        let message = FromServer::decode(message)?;
        if let FromServer::Size(size) = message {
            self.picture = Some(Picture::new(size));
            self.changed = Marks::new(size, false);
            self.is_new = true;
            return Ok(None);
        }
        match (message, &mut self.picture) {
            (FromServer::Blocks(message), Some(Picture { size, pixels })) => {
                let blocks = blocks(*size, message)?;
                for (place, _) in &blocks {
                    self.changed.set(place.column, place.row);
                }
                let count = threads(blocks.len());
                while self.unpackers.len() < count {
                    self.unpackers.push(Unpacker::new()?);
                }
                put(*size, pixels, &blocks, &mut self.unpackers[..count])?;
                Ok(None)
            }
            (FromServer::End { flags }, Some(picture)) => {
                let none = Marks::new(picture.size, false);
                Ok(Some(Complete {
                    flags,
                    is_new: std::mem::take(&mut self.is_new),
                    changed: std::mem::replace(&mut self.changed, none),
                    pixels: &picture.pixels,
                }))
            }
            (FromServer::Blocks(_) | FromServer::End { .. }, None) => {
                Err(bad("a picture without a size"))
            }
            (FromServer::Start { .. } | FromServer::Size(_), _) => {
                Err(bad("a second start of the picture"))
            }
        }
    }
}

/// Unpacks the blocks into the picture. Each thread takes one row of blocks after the
/// other.
fn put(
    size: Size,
    pixels: &mut [u8],
    blocks: &[(Place, &[u8])],
    unpackers: &mut [Unpacker],
) -> io::Result<()> {
    let mut bands = pixels.chunks_mut(size.stride() * BLOCK as usize);
    let mut before = 0;
    let rows = blocks
        .chunk_by(|(one, _), (next, _)| one.row == next.row)
        .map(|blocks| {
            let row = blocks[0].0.row as usize;
            let band = bands.nth(row - before);
            before = row + 1;
            (blocks, band.expect("a block is inside of the picture"))
        });
    let rows = Mutex::new(rows);
    let next = || rows.lock().unwrap_or_else(PoisonError::into_inner).next();
    spread(unpackers, |unpacker| {
        while let Some((blocks, band)) = next() {
            for (place, packed) in blocks {
                let block = unpacker.unpack(*place, packed)?;
                let rows = band.chunks_mut(size.stride());
                for (to, from) in rows.zip(block.chunks_exact(place.row_bytes())) {
                    to[place.offset()..][..from.len()].copy_from_slice(from);
                }
            }
        }
        Ok(())
    })?;
    Ok(())
}

impl Complete<'_> {
    /// Writes the marked blocks into a file that has the pictures of the display
    /// protocol. What is between them may be written too.
    pub fn write(&self, marks: &Marks, file: &File) -> io::Result<()> {
        let size = marks.size();
        for (row, piece) in marks.pieces() {
            let first = (row * BLOCK) as usize;
            let last = (first + BLOCK as usize).min(size.height as usize) - 1;
            let start = first * size.stride() + piece.start;
            let end = last * size.stride() + piece.end;
            file.write_all_at(&self.pixels[start..end], start as u64)?;
        }
        Ok(())
    }

    #[cfg(any(test, fuzzing))]
    pub fn pixels(&self) -> &[u8] {
        self.pixels
    }
}
