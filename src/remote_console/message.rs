//! The messages of the channels `picture`, `input`, `clipboard`, `sound` and `microphone`
//! (section 6a of the design).
//! A number has its lowest byte first, and the first byte of a message is its kind.
//!
//! Neither side trusts the other one. What the client gets from a server is
//! checked before it is unpacked (V12): the place of a block, and that its content
//! has exactly the size of this place.

use std::io;

use vmlab_hv_display::{FrameFlags, Message};
use zstd::bulk::{Compressor, Decompressor};

use super::picture::{BLOCK, BLOCK_BYTES, Place, Size};

/// Codecs for an area that changes all the time (V6), as bits. Each side says which
/// ones it has, and only those that both have may be used. There is none yet.
pub const CODECS: u32 = 0;

/// The level of zstd. A higher one takes longer than it saves on a home network.
const LEVEL: i32 = 1;

/// A message with blocks goes out at this size, so that the client unpacks the
/// first ones while the server packs the rest. With one block more it stays far
/// below the limit of 1 MiB for a message.
const FULL: usize = 256 * 1024;

/// A display message that is longer than this is packed.
const PACK_FROM: usize = 4096;

/// The largest display message of an `input` channel: a cursor with 1024 pixels on
/// each side.
const DISPLAY: usize = 24 + 1024 * 1024 * 4;

/// The largest display message of a channel with sound. A piece of vmlab-hv has some
/// milliseconds and is much shorter.
const SOUND: usize = 128 * 1024;

const START: u8 = 1;
const SHOWN: u8 = 2;

const SIZE: u8 = 2;
const BLOCKS: u8 = 3;
/// Kept for an area with a codec: its number, its place and its data.
const AREA: u8 = 4;
const END: u8 = 5;

const PLAIN: u8 = 1;
const PACKED: u8 = 2;

pub(super) fn bad(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why)
}

/// Takes the first `N` bytes.
fn take<const N: usize>(bytes: &mut &[u8]) -> io::Result<[u8; N]> {
    let (first, rest) = bytes
        .split_first_chunk()
        .ok_or_else(|| bad("a message of the console is too short"))?;
    *bytes = rest;
    Ok(*first)
}

fn all_used(bytes: &[u8]) -> io::Result<()> {
    match bytes {
        [] => Ok(()),
        _ => Err(bad("a message of the console is too long")),
    }
}

// ---- The channel `picture` -----------------------------------------------

/// What the client sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FromClient {
    /// The first message.
    Start { codecs: u32 },
    /// The viewer is done with all pictures up to this one. They count from 1.
    Shown(u64),
}

impl FromClient {
    pub fn encode(self) -> Vec<u8> {
        match self {
            Self::Start { codecs } => [&[START][..], &codecs.to_le_bytes()].concat(),
            Self::Shown(number) => [&[SHOWN][..], &number.to_le_bytes()].concat(),
        }
    }

    pub fn decode(mut bytes: &[u8]) -> io::Result<Self> {
        let message = match take(&mut bytes)? {
            [START] => Self::Start {
                codecs: u32::from_le_bytes(take(&mut bytes)?),
            },
            [SHOWN] => Self::Shown(u64::from_le_bytes(take(&mut bytes)?)),
            _ => return Err(bad("an unknown message for the picture")),
        };
        all_used(bytes)?;
        Ok(message)
    }
}

/// What the server sends.
#[derive(Debug, PartialEq, Eq)]
pub enum FromServer<'a> {
    /// The first message: the codecs that both sides have.
    Start { codecs: u32 },
    /// From now on the picture has this size. It is black until blocks come.
    Size(Size),
    /// Blocks that changed, for [`blocks`].
    Blocks(&'a [u8]),
    /// The picture is complete and can be shown.
    End { flags: FrameFlags },
}

impl<'a> FromServer<'a> {
    /// Blocks are encoded by a [`Packer`].
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Self::Start { codecs } => [&[START][..], &codecs.to_le_bytes()].concat(),
            Self::Size(size) => [
                &[SIZE][..],
                &size.width().to_le_bytes(),
                &size.height().to_le_bytes(),
            ]
            .concat(),
            Self::Blocks(blocks) => [&[BLOCKS][..], blocks].concat(),
            Self::End { flags } => [&[END][..], &flags.0.to_le_bytes()].concat(),
        }
    }

    pub fn decode(mut bytes: &'a [u8]) -> io::Result<Self> {
        let message = match take(&mut bytes)? {
            [START] => Self::Start {
                codecs: u32::from_le_bytes(take(&mut bytes)?),
            },
            [SIZE] => {
                let width = u32::from_le_bytes(take(&mut bytes)?);
                let height = u32::from_le_bytes(take(&mut bytes)?);
                let size = Size::new(width, height);
                Self::Size(size.ok_or_else(|| bad("the picture has no possible size"))?)
            }
            [BLOCKS] => return Ok(Self::Blocks(bytes)),
            [AREA] => return Err(bad("an area with a codec that was not agreed on")),
            [END] => Self::End {
                flags: FrameFlags(u16::from_le_bytes(take(&mut bytes)?)),
            },
            _ => return Err(bad("an unknown message with a picture")),
        };
        all_used(bytes)?;
        Ok(message)
    }
}

/// Puts blocks into messages.
pub struct Packer {
    zstd: Compressor<'static>,
    message: Vec<u8>,
}

impl Packer {
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            zstd: Compressor::new(LEVEL)?,
            message: Vec::new(),
        })
    }

    /// Adds the block at this column and row. The blocks have to come in their order,
    /// row by row. It gives a message when one is full.
    pub fn add(&mut self, column: u32, row: u32, pixels: &[u8]) -> io::Result<Option<Vec<u8>>> {
        let message = &mut self.message;
        if message.is_empty() {
            message.push(BLOCKS);
        }
        // `Size` allows no side with more blocks than that.
        message.extend((column as u16).to_le_bytes());
        message.extend((row as u16).to_le_bytes());
        let start = message.len() + 4;
        message.resize(start + zstd::zstd_safe::compress_bound(pixels.len()), 0);
        let len = self
            .zstd
            .compress_to_buffer(pixels, &mut message[start..])?;
        message[start - 4..start].copy_from_slice(&(len as u32).to_le_bytes());
        message.truncate(start + len);
        Ok((message.len() >= FULL).then(|| std::mem::take(message)))
    }

    /// The rest, if there is one.
    pub fn finish(&mut self) -> Option<Vec<u8>> {
        (!self.message.is_empty()).then(|| std::mem::take(&mut self.message))
    }
}

/// The blocks of a message, still packed. Each one is inside of the picture, and none
/// comes twice, so what a small message can unpack to is one picture at most.
pub fn blocks(size: Size, mut bytes: &[u8]) -> io::Result<Vec<(Place, &[u8])>> {
    let mut blocks: Vec<(Place, _)> = Vec::new();
    while !bytes.is_empty() {
        let column = u32::from(u16::from_le_bytes(take(&mut bytes)?));
        let row = u32::from(u16::from_le_bytes(take(&mut bytes)?));
        let len = u32::from_le_bytes(take(&mut bytes)?) as usize;
        let place = size
            .place(column, row)
            .ok_or_else(|| bad("a block is outside of the picture"))?;
        let is_next = |(last, _): &(Place, _)| (last.row, last.column) < (row, column);
        if !blocks.last().is_none_or(is_next) {
            return Err(bad("the blocks are not in their order"));
        }
        let (packed, rest) = bytes
            .split_at_checked(len)
            .ok_or_else(|| bad("a block was cut off"))?;
        blocks.push((place, packed));
        bytes = rest;
    }
    Ok(blocks)
}

/// Unpacks blocks.
pub struct Unpacker {
    zstd: Decompressor<'static>,
    pixels: Vec<u8>,
}

impl Unpacker {
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            zstd: Decompressor::new()?,
            pixels: vec![0; BLOCK_BYTES],
        })
    }

    /// The pixels of the block for this place.
    pub fn unpack(&mut self, place: Place, packed: &[u8]) -> io::Result<&[u8]> {
        let pixels = &mut self.pixels[..place.bytes()];
        unpack(&mut self.zstd, packed, pixels)?;
        Ok(pixels)
    }
}

/// Unpacks what has to fill `target` exactly, and says so itself before.
fn unpack(zstd: &mut Decompressor<'_>, packed: &[u8], target: &mut [u8]) -> io::Result<()> {
    let wrong = || bad("a part of a console message has another size than it must have");
    if unpacked_size(packed) != Some(target.len()) {
        return Err(wrong());
    }
    match zstd.decompress_to_buffer(packed, target) {
        Ok(len) if len == target.len() => Ok(()),
        Ok(_) => Err(wrong()),
        Err(error) => Err(io::Error::new(io::ErrorKind::InvalidData, error)),
    }
}

/// What the data says about itself.
fn unpacked_size(packed: &[u8]) -> Option<usize> {
    let size = zstd::zstd_safe::get_frame_content_size(packed).ok()??;
    size.try_into().ok()
}

// ---- The channel `input` -------------------------------------------------

/// If the client may send it: what the user does.
pub fn is_input(message: &Message) -> bool {
    matches!(
        message,
        Message::Key { .. }
            | Message::PointerAbs { .. }
            | Message::Buttons { .. }
            | Message::Scroll { .. }
            | Message::RequestSize { .. }
    )
}

/// If the server may send it: the cursor and the lamps of the keyboard.
pub fn is_state(message: &Message) -> bool {
    matches!(
        message,
        Message::CursorShape { .. } | Message::CursorState { .. } | Message::LedState { .. }
    )
}

/// A message of the display protocol, which has its own check of each field.
pub fn encode_display(message: &Message) -> io::Result<Vec<u8>> {
    let bytes = message.encode()?;
    if bytes.len() <= PACK_FROM {
        return Ok([&[PLAIN][..], &bytes].concat());
    }
    let packed = zstd::bulk::compress(&bytes, LEVEL)?;
    Ok([&[PACKED][..], &packed].concat())
}

/// What the client sent.
pub fn decode_input(bytes: &[u8]) -> io::Result<Message> {
    match bytes {
        // Input is never long enough to be packed.
        [PLAIN, message @ ..] => Message::decode(message),
        _ => Err(bad("an unknown message with input")),
    }
    .and_then(|message| match is_input(&message) {
        true => Ok(message),
        false => Err(bad("a display message that is no input")),
    })
}

/// What the server sent.
pub fn decode_state(bytes: &[u8]) -> io::Result<Message> {
    let message = match bytes {
        [PLAIN, message @ ..] => Message::decode(message)?,
        [PACKED, packed @ ..] => unpack_display(packed, DISPLAY)?,
        _ => return Err(bad("an unknown message with a cursor")),
    };
    match is_state(&message) {
        true => Ok(message),
        false => Err(bad("a display message that is no cursor")),
    }
}

fn unpack_display(packed: &[u8], limit: usize) -> io::Result<Message> {
    let size = unpacked_size(packed)
        .filter(|size| *size <= limit)
        .ok_or_else(|| bad("a display message is too large"))?;
    let mut message = vec![0; size];
    unpack(&mut Decompressor::new()?, packed, &mut message)?;
    Message::decode(&message)
}

// ---- The channels `sound` and `microphone` -------------------------------

/// Packs the messages of sound. Silence gets very short, and a piece that does not get
/// shorter goes out as it is, so this loses nothing and holds nothing back.
pub struct SoundPacker(Compressor<'static>);

impl SoundPacker {
    pub fn new() -> io::Result<Self> {
        Ok(Self(Compressor::new(LEVEL)?))
    }

    pub fn encode(&mut self, message: &Message) -> io::Result<Vec<u8>> {
        let bytes = message.encode()?;
        if bytes.len() > SOUND {
            return Err(bad("a piece of sound is too long"));
        }
        let packed = self.0.compress(&bytes)?;
        Ok(match packed.len() < bytes.len() {
            true => [&[PACKED][..], &packed].concat(),
            false => [&[PLAIN][..], &bytes].concat(),
        })
    }
}

/// What the other side sent with sound. Which of these messages it may send there is
/// for the caller to say.
pub fn decode_sound(bytes: &[u8]) -> io::Result<Message> {
    match bytes {
        [PLAIN, message @ ..] if message.len() <= SOUND => Message::decode(message),
        [PACKED, packed @ ..] => unpack_display(packed, SOUND),
        _ => Err(bad("an unknown message with sound")),
    }
}

// ---- The channel `clipboard` ---------------------------------------------

const GET: u8 = 1;
const TEXT: u8 = 2;
const TEXT_END: u8 = 3;
const FAILED: u8 = 4;

/// The client asks with `Get`, or gives a text. The server answers `Get` with a text,
/// and a text with `End`. A text is any number of parts and then `End`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clip<'a> {
    Get,
    /// A part. It can end in the middle of a character.
    Text(&'a [u8]),
    End,
    /// The server has no other answer. The text says why.
    Failed(&'a str),
}

impl<'a> Clip<'a> {
    pub fn encode(self) -> Vec<u8> {
        let (kind, content) = match self {
            Self::Get => (GET, &b""[..]),
            Self::Text(part) => (TEXT, part),
            Self::End => (TEXT_END, &b""[..]),
            Self::Failed(why) => (FAILED, why.as_bytes()),
        };
        [&[kind], content].concat()
    }

    pub fn decode(bytes: &'a [u8]) -> io::Result<Self> {
        match bytes {
            [GET] => Ok(Self::Get),
            [TEXT, part @ ..] => Ok(Self::Text(part)),
            [TEXT_END] => Ok(Self::End),
            [FAILED, why @ ..] => std::str::from_utf8(why)
                .map(Self::Failed)
                .map_err(|_| bad("an error that is not UTF-8")),
            _ => Err(bad("an unknown message for the clipboard")),
        }
    }
}

const _: () = assert!(BLOCK * BLOCK * 4 == BLOCK_BYTES as u32);
