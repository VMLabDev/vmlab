//! The buffers of the SEP's key store endpoint (card #3044, F2 of
//! `card-3037.md`): a request is read from the guest's input buffer and an
//! answer is written into its output buffer, both through the SEP's DART.
//!
//! **Source.** The trace of a real SEP, `hv/docs/plans/phase-macos-m1/
//! reports/card-3037.md`, sections 2 and 4 (mark TR): offsets, sizes and
//! classes, and no value. What this file makes of a class is a choice of
//! ours where it says INF.
//!
//! **The 16 bytes at +0x04 are a plain head checksum (TR, card #3391).** An
//! answer carries a fresh one over the rest of the answer, and our own 27.3.1
//! boots show the driver accepts it and boots past the key store. [`answer`]
//! builds the two answers this model gives an output to, 0x4d and 0x2a; every
//! other command still replies with a status only.
//!
//! The guest is hostile input here. The size of a request is checked
//! against the length that the guest set up, the DART checks each address,
//! and a size that a request names for a part of its own is checked against
//! the end of the request. Nothing of a buffer is logged.

/// The page in which the control endpoint's set-up gives an address (TR).
pub const PAGE: u64 = 4096;
/// The bytes of a request's head, and the smallest request. A 27.3.1 guest's
/// head is 0x58, shorter than the 13.7.8 trace's 0x60 (TR, our own boots).
pub const REQUEST_HEAD: usize = 0x58;
/// The bytes of an answer's head; the command's body follows it (TR,
/// card-3037 section 4).
pub const ANSWER_HEAD: usize = 0x50;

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
    /// A version or a form of the command that the model does not have.
    NotBuilt,
    /// More key bags than the model keeps.
    TooMany,
    /// The state of a session, for which the user gave no data (card #3694).
    NoSessionData,
    /// A block for the password of a user, whose fields the user's data does
    /// not name, or not all of them (card #3859).
    NoBlockData,
}

/// The commands whose request has a part at a place that is known: the
/// command and the offset of the part's size word (TR). A part is that word
/// and then as many bytes, padded to 4.
pub const PARTS: [(u8, usize); 3] = [(0x22, 0x68), (0x2a, 0x60), (0x47, 0x90)];

/// Where the word with the version of the command is (TR, our own 27.3.1
/// boots), which chooses the form of the request and of its answer.
pub const VERSION: usize = 0x54;
/// Where the fields of the command begin.
pub const BODY: usize = 0x58;

/// A request that was read and checked. It can hold a password: its bytes are
/// cleared when it is dropped, and `Debug` does not show them.
#[derive(Clone, PartialEq, Eq)]
pub struct Request {
    bytes: zeroize::Zeroizing<Vec<u8>>,
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Request({} bytes)", self.bytes.len())
    }
}

impl Request {
    /// The request of `command` in `bytes`, which has the size that its
    /// message names.
    pub fn parse(command: u8, bytes: Vec<u8>) -> Result<Self, Bad> {
        let bytes = zeroize::Zeroizing::new(bytes);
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

    /// The whole request.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The version of the command.
    pub fn version(&self) -> Option<u32> {
        let word = self.bytes.get(VERSION..BODY)?.try_into().ok()?;
        Some(u32::from_le_bytes(word))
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

    /// The word behind the padded part whose size word is at `offset`.
    /// `None`: the request ends before it.
    fn word_behind(&self, offset: usize) -> Option<u32> {
        let len = self.part(offset).ok()?.len().next_multiple_of(4);
        let word = self.bytes.get(offset + 4 + len..)?.first_chunk()?;
        Some(u32::from_le_bytes(*word))
    }

    /// Whether our rule makes the head's checksum. It does for a 27.3.1 guest
    /// (TR, our boots), and not for one whose rule differs, a 13.5 one (card
    /// #3044).
    pub fn has_known_checksum(&self) -> bool {
        digest16(&self.bytes[0x14..])[..] == self.bytes[0x04..0x14]
    }
}

/// The command that carries an operation on the keys of a volume (TR, card
/// #3593: the 27.3.1 guest sends it with 160 bytes).
pub const VOLUME: u8 = 0x47;
/// Where [`VOLUME`] of a 27.3.1 guest has a part, with the operation in the
/// word behind it (TR, card #3593).
pub const VOLUME_PART: usize = 0x60;
/// The operation with which the setup of a fresh 27.3.1 asks if the SEP
/// protects the system's data, and in which state that protection is (TR,
/// card #3593: the number is the guest's).
pub const PROTECTION_STATE: u32 = 0x1a;
/// The status with which the key store says that it does not support what a
/// request asks for (TR, card #3593: the driver of the 27.3.1 guest gives its
/// caller the error "unsupported" for it).
pub const UNSUPPORTED: u8 = 0xf4;
/// The operation with which the setup of a fresh 27.3.1 asks if the machine
/// has an owner (TR, card #3593: the number is the guest's).
pub const OWNER: u32 = 0x11;
/// The status with which the key store says that what a request asks for is
/// not there (`card-3037.md`: a session that is not there).
pub const NOT_THERE: u8 = 0xfd;

/// The status of `command` where the request's body decides it, or `None`
/// where the command alone does.
///
/// This model keeps no keys and protects no data, so it does not support
/// [`PROTECTION_STATE`], and it keeps no identity of an [`OWNER`], so there is
/// none (card #3593). "Done" without an output is no answer to them (P2 of
/// `card-3037.md`): the setup of 27.3.1 then takes the state of the machine
/// for damaged. A guest whose head checksum our rule does not reproduce, a
/// 13.5 one, keeps the status that it got before.
pub fn status(command: u8, req: &Request) -> Option<u8> {
    if command != VOLUME || !req.has_known_checksum() {
        return None;
    }
    match req.word_behind(VOLUME_PART)? {
        PROTECTION_STATE => Some(UNSUPPORTED),
        OWNER => Some(NOT_THERE),
        _ => None,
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

/// The answer to `req` with `body` behind the head, which gives back the
/// fields of the request's head and the version of the command.
pub fn answer_with(req: &Request, body: &[u8]) -> Vec<u8> {
    let mut answer = Vec::with_capacity(BODY + body.len());
    answer.resize(BODY, 0);
    answer[..ANSWER_HEAD].copy_from_slice(&req.head()[..ANSWER_HEAD]);
    answer[VERSION..].copy_from_slice(&req.head()[VERSION..BODY]);
    answer.extend(body);
    let checksum = digest16(&answer[0x14..]);
    answer[0x04..0x14].copy_from_slice(&checksum);
    answer
}

/// The first 16 bytes of the SHA-256 of `data`: the head checksum rule a guest
/// uses, confirmed on the requests our own guest sends (TR, card #3391).
pub fn digest16(data: &[u8]) -> [u8; 16] {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(data);
    let mut out = [0u8; 16];
    out.copy_from_slice(&digest[..16]);
    out
}

/// The answer to `command`, built from the request `req`, or `None` for a
/// command this model gives no output to (it replies with a status only).
///
/// Only 0x4d (negotiate) and 0x2a (set_env) carry an output. Shown by our own
/// 27.3.1 boots (TR): with these answers the driver negotiates its ipc-header
/// version and boots past the key store. The head (0x50 bytes) gives back the
/// request's shared fields; the checksum at +0x04 covers the rest of the
/// answer; a command's body follows the head.
pub fn answer(command: u8, req: &Request) -> Option<Vec<u8>> {
    // (answer length, the ipc-header version the body names at +0x50).
    let (size, version): (usize, Option<u32>) = match command {
        0x4d => (ANSWER_HEAD + 12, Some(2)),
        0x2a => (ANSWER_HEAD + 8, None),
        _ => return None,
    };
    // Answer only a guest whose head checksum our rule reproduces, so we can
    // make the answer's checksum too.
    if !req.has_known_checksum() {
        return None;
    }
    let mut answer = vec![0u8; size];
    // Give back the head fields the answer shares with the request.
    answer[..ANSWER_HEAD].copy_from_slice(&req.head()[..ANSWER_HEAD]);
    // 0x4d names the version the driver reads as the first word of the body.
    if let Some(version) = version {
        answer[ANSWER_HEAD..ANSWER_HEAD + 4].copy_from_slice(&version.to_le_bytes());
    }
    // The head checksum covers the answer from +0x14 to its end.
    let checksum = digest16(&answer[0x14..]);
    answer[0x04..0x14].copy_from_slice(&checksum);
    Some(answer)
}
