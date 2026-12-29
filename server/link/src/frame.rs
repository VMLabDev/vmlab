//! The frames of the connection (section 2.4 of the design). No I/O.
//!
//! ```text
//! length u16 | type u8 | flags u8 | channel u32 | data (length bytes)
//! ```
//!
//! All numbers are little-endian. No flag has a meaning yet, so each must be
//! zero.

use super::limits::{FRAME_DATA, OPEN_DATA, REFUSE_TEXT};

pub const HEADER: usize = 8;

/// The longest frame.
pub const FRAME_SIZE: usize = HEADER + FRAME_DATA;

const OPEN: u8 = 1;
const ACCEPT: u8 = 2;
const REFUSE: u8 = 3;
const DATA: u8 = 4;
const WINDOW: u8 = 5;
const END: u8 = 6;
const RESET: u8 = 7;
const PING: u8 = 8;
const PONG: u8 = 9;
const BYE: u8 = 10;

/// A rule of the protocol that the other side broke. It ends the connection
/// (C17).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Violation {
    #[error("a frame is longer than allowed")]
    TooLong,
    #[error("a frame has an unknown type")]
    UnknownType,
    #[error("a frame has an unknown flag")]
    UnknownFlag,
    #[error("a frame does not have the form of its type")]
    Malformed,
    #[error("a frame names a channel that was never opened")]
    NeverOpened,
    #[error("the server opened a channel")]
    ServerOpened,
    #[error("a channel number is out of order")]
    ChannelNumber,
    #[error("a channel sent something that its state does not allow")]
    WrongState,
    #[error("a channel sent more data than its window allows")]
    OverWindow,
    #[error("a window is larger than allowed")]
    WindowTooLarge,
    #[error("too many channels were opened without waiting for the answers")]
    TooManyOpens,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Frame<'a> {
    Open {
        channel: u32,
        kind: u16,
        window: u32,
        data: &'a [u8],
    },
    Accept {
        channel: u32,
        window: u32,
    },
    Refuse {
        channel: u32,
        code: u16,
        text: &'a str,
    },
    Data {
        channel: u32,
        data: &'a [u8],
    },
    Window {
        channel: u32,
        bytes: u32,
    },
    End {
        channel: u32,
    },
    Reset {
        channel: u32,
        code: u16,
    },
    Ping([u8; 8]),
    Pong([u8; 8]),
    Bye(u16),
}

/// Writes a header for `len` bytes of data that follow it.
fn header(out: &mut Vec<u8>, kind: u8, channel: u32, len: usize) {
    debug_assert!(len <= FRAME_DATA);
    out.extend_from_slice(&(len as u16).to_le_bytes());
    out.extend_from_slice(&[kind, 0]);
    out.extend_from_slice(&channel.to_le_bytes());
}

/// Starts a `DATA` frame. The caller appends exactly `len` bytes.
pub fn data_header(out: &mut Vec<u8>, channel: u32, len: usize) {
    header(out, DATA, channel, len);
}

impl<'a> Frame<'a> {
    pub fn encode(&self, out: &mut Vec<u8>) {
        match *self {
            Frame::Open {
                channel,
                kind,
                window,
                data,
            } => {
                header(out, OPEN, channel, 6 + data.len());
                out.extend_from_slice(&kind.to_le_bytes());
                out.extend_from_slice(&window.to_le_bytes());
                out.extend_from_slice(data);
            }
            Frame::Accept { channel, window } => {
                header(out, ACCEPT, channel, 4);
                out.extend_from_slice(&window.to_le_bytes());
            }
            Frame::Refuse {
                channel,
                code,
                text,
            } => {
                header(out, REFUSE, channel, 2 + text.len());
                out.extend_from_slice(&code.to_le_bytes());
                out.extend_from_slice(text.as_bytes());
            }
            Frame::Data { channel, data } => {
                data_header(out, channel, data.len());
                out.extend_from_slice(data);
            }
            Frame::Window { channel, bytes } => {
                header(out, WINDOW, channel, 4);
                out.extend_from_slice(&bytes.to_le_bytes());
            }
            Frame::End { channel } => header(out, END, channel, 0),
            Frame::Reset { channel, code } => {
                header(out, RESET, channel, 2);
                out.extend_from_slice(&code.to_le_bytes());
            }
            Frame::Ping(token) => {
                header(out, PING, 0, 8);
                out.extend_from_slice(&token);
            }
            Frame::Pong(token) => {
                header(out, PONG, 0, 8);
                out.extend_from_slice(&token);
            }
            Frame::Bye(code) => {
                header(out, BYE, 0, 2);
                out.extend_from_slice(&code.to_le_bytes());
            }
        }
    }

    fn parse(kind: u8, channel: u32, data: &'a [u8]) -> Result<Self, Violation> {
        // `PING`, `PONG` and `BYE` belong to the connection, all others to a
        // channel, and channels count from 1.
        if (channel == 0) != matches!(kind, PING | PONG | BYE) {
            return Err(if kind == 0 || kind > BYE {
                Violation::UnknownType
            } else {
                Violation::Malformed
            });
        }
        Ok(match kind {
            OPEN => {
                let (kind, rest) = split_u16(data)?;
                let (window, data) = split_u32(rest)?;
                if data.len() > OPEN_DATA {
                    return Err(Violation::TooLong);
                }
                Frame::Open {
                    channel,
                    kind,
                    window,
                    data,
                }
            }
            ACCEPT => Frame::Accept {
                channel,
                window: u32::from_le_bytes(exact(data)?),
            },
            REFUSE => {
                let (code, text) = split_u16(data)?;
                if text.len() > REFUSE_TEXT {
                    return Err(Violation::TooLong);
                }
                Frame::Refuse {
                    channel,
                    code,
                    text: std::str::from_utf8(text).map_err(|_| Violation::Malformed)?,
                }
            }
            // An empty one would cost its sender no window.
            DATA if data.is_empty() => return Err(Violation::Malformed),
            DATA => Frame::Data { channel, data },
            WINDOW => match u32::from_le_bytes(exact(data)?) {
                0 => return Err(Violation::Malformed),
                bytes => Frame::Window { channel, bytes },
            },
            END => {
                let [] = exact(data)?;
                Frame::End { channel }
            }
            RESET => Frame::Reset {
                channel,
                code: u16::from_le_bytes(exact(data)?),
            },
            PING => Frame::Ping(exact(data)?),
            PONG => Frame::Pong(exact(data)?),
            BYE => Frame::Bye(u16::from_le_bytes(exact(data)?)),
            _ => return Err(Violation::UnknownType),
        })
    }
}

fn exact<const N: usize>(data: &[u8]) -> Result<[u8; N], Violation> {
    data.try_into().map_err(|_| Violation::Malformed)
}

fn split_u16(data: &[u8]) -> Result<(u16, &[u8]), Violation> {
    let (head, rest) = data.split_first_chunk().ok_or(Violation::Malformed)?;
    Ok((u16::from_le_bytes(*head), rest))
}

fn split_u32(data: &[u8]) -> Result<(u32, &[u8]), Violation> {
    let (head, rest) = data.split_first_chunk().ok_or(Violation::Malformed)?;
    Ok((u32::from_le_bytes(*head), rest))
}

/// Finds the frames in a stream of bytes. Its buffer has a fixed size.
pub struct Decoder {
    buffer: Box<[u8]>,
    start: usize,
    end: usize,
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Decoder {
    /// Room for eight frames, so that one read can take several.
    const SIZE: usize = 8 * FRAME_SIZE;

    pub fn new() -> Self {
        Self {
            buffer: vec![0; Self::SIZE].into_boxed_slice(),
            start: 0,
            end: 0,
        }
    }

    /// Where the next bytes go. Never empty when [`Self::next_frame`] was called
    /// until it returned `None`, because a started frame is shorter than the
    /// buffer.
    pub fn space(&mut self) -> &mut [u8] {
        self.buffer.copy_within(self.start..self.end, 0);
        self.end -= self.start;
        self.start = 0;
        &mut self.buffer[self.end..]
    }

    /// `count` bytes were written to [`Self::space`].
    pub fn filled(&mut self, count: usize) {
        self.end += count;
        assert!(self.end <= self.buffer.len(), "filled more than the space");
    }

    /// Bytes of a frame that has started and is not complete.
    pub fn in_frame(&self) -> bool {
        self.start != self.end
    }

    pub fn next_frame(&mut self) -> Result<Option<Frame<'_>>, Violation> {
        let bytes = &self.buffer[self.start..self.end];
        let Some((head, rest)) = bytes.split_first_chunk::<HEADER>() else {
            return Ok(None);
        };
        let [l0, l1, kind, flags, c0, c1, c2, c3] = *head;
        let len = usize::from(u16::from_le_bytes([l0, l1]));
        // Refused from the header alone, before the data is waited for.
        if len > FRAME_DATA {
            return Err(Violation::TooLong);
        }
        if flags != 0 {
            return Err(Violation::UnknownFlag);
        }
        let Some(data) = rest.get(..len) else {
            return Ok(None);
        };
        self.start += HEADER + len;
        Frame::parse(kind, u32::from_le_bytes([c0, c1, c2, c3]), data).map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(bytes: &[u8]) -> Result<Vec<String>, Violation> {
        let mut decoder = Decoder::new();
        let mut frames = Vec::new();
        for byte in bytes {
            decoder.space()[0] = *byte;
            decoder.filled(1);
            while let Some(frame) = decoder.next_frame()? {
                frames.push(format!("{frame:?}"));
            }
        }
        assert!(!decoder.in_frame(), "bytes are left over");
        Ok(frames)
    }

    #[test]
    fn each_frame_reads_back_the_same_byte_by_byte() {
        let long = vec![7; FRAME_DATA];
        let frames = [
            Frame::Open {
                channel: 1,
                kind: 3,
                window: 65536,
                data: b"abc",
            },
            Frame::Accept {
                channel: 1,
                window: 1,
            },
            Frame::Refuse {
                channel: 2,
                code: 9,
                text: "no",
            },
            Frame::Data {
                channel: 1,
                data: &long,
            },
            Frame::Window {
                channel: 1,
                bytes: 5,
            },
            Frame::End { channel: 1 },
            Frame::Reset {
                channel: u32::MAX,
                code: 4,
            },
            Frame::Ping(*b"12345678"),
            Frame::Pong(*b"87654321"),
            Frame::Bye(1),
        ];
        let mut bytes = Vec::new();
        for frame in &frames {
            frame.encode(&mut bytes);
        }
        let expected: Vec<_> = frames.iter().map(|f| format!("{f:?}")).collect();
        assert_eq!(decode(&bytes).unwrap(), expected);
    }

    #[test]
    fn a_frame_that_is_too_large_is_refused_from_its_header() {
        let mut bytes = Vec::new();
        header(&mut bytes, DATA, 1, FRAME_DATA);
        let mut decoder = Decoder::new();
        decoder.space()[..8].copy_from_slice(&bytes);
        decoder.filled(8);
        assert_eq!(
            decoder.next_frame(),
            Ok(None),
            "the largest frame is allowed"
        );

        bytes[..2].copy_from_slice(&(FRAME_DATA as u16 + 1).to_le_bytes());
        let mut decoder = Decoder::new();
        decoder.space()[..8].copy_from_slice(&bytes);
        decoder.filled(8);
        assert_eq!(decoder.next_frame(), Err(Violation::TooLong));
    }

    #[test]
    fn a_frame_without_the_form_of_its_type_is_refused() {
        let frame = |kind: u8, flags: u8, channel: u32, data: &[u8]| {
            let mut bytes = Vec::new();
            header(&mut bytes, kind, channel, data.len());
            bytes[3] = flags;
            bytes.extend_from_slice(data);
            decode(&bytes).unwrap_err()
        };
        assert_eq!(frame(0, 0, 1, b""), Violation::UnknownType);
        assert_eq!(frame(11, 0, 0, b""), Violation::UnknownType);
        assert_eq!(frame(11, 0, 1, b""), Violation::UnknownType);
        assert_eq!(frame(END, 1, 1, b""), Violation::UnknownFlag);
        for (kind, channel, data) in [
            (OPEN, 1, &b"12345"[..]),
            (OPEN, 0, b"123456"),
            (ACCEPT, 1, b"123"),
            (ACCEPT, 1, b"12345"),
            (REFUSE, 1, b"1"),
            (REFUSE, 1, b"12\xff"),
            (DATA, 1, b""),
            (DATA, 0, b"x"),
            (WINDOW, 1, &[0; 4]),
            (WINDOW, 1, b"1"),
            (END, 1, b"x"),
            (RESET, 1, b""),
            (PING, 0, b"1234567"),
            (PING, 1, b"12345678"),
            (PONG, 0, b"123456789"),
            (BYE, 0, b""),
        ] {
            assert_eq!(
                frame(kind, 0, channel, data),
                Violation::Malformed,
                "{kind}"
            );
        }
        assert_eq!(
            frame(OPEN, 0, 1, &[0; 6 + OPEN_DATA + 1]),
            Violation::TooLong
        );
        assert_eq!(
            frame(REFUSE, 0, 1, &[b'a'; 2 + REFUSE_TEXT + 1]),
            Violation::TooLong
        );
    }
}
