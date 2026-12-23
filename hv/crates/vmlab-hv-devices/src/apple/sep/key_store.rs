//! The buffers of the SEP's key store endpoint (card #3044, F2 of
//! `card-3037.md`): a request is read from the guest's input buffer and an
//! answer is written into its output buffer, both through the SEP's DART.
//!
//! **Source.** The trace of a real SEP, `hv/docs/plans/phase-macos-m1/
//! reports/card-3037.md`, sections 2 and 4 (mark TR): offsets, sizes and
//! classes, and no value. What this file makes of a class is a choice of
//! ours where it says INF.
//!
//! **No answer has an output yet (TR, card #3044, boot c3044a1).** The 13.5
//! kernel checks what an answer holds. It refused 6 of 6 answers to 0x1b that
//! had the layout and the size of the trace and 16 random bytes at +0x04 of
//! the head, where a real answer has bytes that look random. So [`write`] has
//! no caller in the model until a card can make an answer that passes the
//! check. That these 16 bytes are what is checked is INF.
//!
//! The guest is hostile input here. The size of a request is checked
//! against the length that the guest set up, the DART checks each address,
//! and a size that a request names for a part of its own is checked against
//! the end of the request. Nothing of a buffer is logged.

/// The page in which the control endpoint's set-up gives an address (TR).
pub const PAGE: u64 = 4096;
/// The bytes of a request's head, and the smallest request (TR).
pub const REQUEST_HEAD: usize = 0x60;

/// Reads or writes the whole slice at a bus address of the SEP's DART.
/// `false`: a page did not translate.
pub type Read = std::sync::Arc<dyn Fn(u64, &mut [u8]) -> bool + Send + Sync>;
pub type Write = std::sync::Arc<dyn Fn(u64, &[u8]) -> bool + Send + Sync>;

/// One buffer as the guest set it up: its first page and its length in
/// bytes. `None`: that request of the set-up has not come.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Buffer {
    pub page: Option<u32>,
    pub len: Option<u32>,
}

impl Buffer {
    /// The bus address of the buffer's first `size` bytes, if it has them.
    pub fn first(self, size: usize) -> Result<u64, Bad> {
        let (Some(page), Some(len)) = (self.page, self.len) else {
            return Err(Bad::NoBuffer);
        };
        if size as u64 > u64::from(len) {
            return Err(Bad::PastBuffer);
        }
        Ok(u64::from(page) * PAGE)
    }
}

/// The two buffers of the endpoint.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Buffers {
    /// What the guest writes: the requests.
    pub input: Buffer,
    /// What the SEP writes: the answers.
    pub output: Buffer,
}

/// Why a request was not read, or an answer not written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Bad {
    /// The guest has not set the buffer up.
    NoBuffer,
    /// The size is past the length of the buffer.
    PastBuffer,
    /// The DART does not translate a page of it.
    NotMapped,
    /// The request is smaller than its head, or no multiple of 4.
    Size,
    /// A part of the request ends past the request.
    Part,
}

/// The commands whose request has a part at a place that is known: the
/// command and the offset of the part's size word (TR). A part is that word
/// and then as many bytes, padded to 4.
pub const PARTS: [(u8, usize); 3] = [(0x22, 0x68), (0x2a, 0x60), (0x47, 0x90)];

/// A request that was read and checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    bytes: Vec<u8>,
}

impl Request {
    /// The request of `command` in `bytes`, which has the size that its
    /// message names.
    pub fn parse(command: u8, bytes: Vec<u8>) -> Result<Self, Bad> {
        if bytes.len() < REQUEST_HEAD || !bytes.len().is_multiple_of(4) {
            return Err(Bad::Size);
        }
        let request = Self { bytes };
        if let Some((_, offset)) = PARTS.iter().find(|part| part.0 == command) {
            request.part(*offset)?;
        }
        Ok(request)
    }

    /// The head.
    pub fn head(&self) -> &[u8; REQUEST_HEAD] {
        self.bytes
            .first_chunk()
            .expect("a parsed request has a head")
    }

    /// The bytes of the part whose size word is at `offset`.
    pub fn part(&self, offset: usize) -> Result<&[u8], Bad> {
        let (size, rest) = self
            .bytes
            .get(offset..)
            .and_then(|tail| tail.split_first_chunk::<4>())
            .ok_or(Bad::Part)?;
        rest.get(..u32::from_le_bytes(*size) as usize)
            .ok_or(Bad::Part)
    }
}

/// The request of `command` with `size` bytes, from the input buffer.
/// `size` is 16 bits of a message, so a request never takes much memory.
pub fn read(buffer: Buffer, command: u8, size: u16, read: &Read) -> Result<Request, Bad> {
    let mut bytes = vec![0; usize::from(size)];
    let address = buffer.first(bytes.len())?;
    if !read(address, &mut bytes) {
        return Err(Bad::NotMapped);
    }
    Request::parse(command, bytes)
}

/// Writes `answer` into the output buffer, and gives its size for the
/// message.
pub fn write(buffer: Buffer, answer: &[u8], write: &Write) -> Result<u16, Bad> {
    let size = u16::try_from(answer.len()).map_err(|_| Bad::Size)?;
    let address = buffer.first(answer.len())?;
    if !write(address, answer) {
        return Err(Bad::NotMapped);
    }
    Ok(size)
}
