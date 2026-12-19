//! The container reader of the boot stage for a kernel collection (phase
//! macos-m1, L2a, card MC3): the files of a restore image that the boot
//! stage reads are Image4 payloads, a DER `SEQUENCE` of
//!
//! 1. the `IA5String` `IM4P`,
//! 2. an `IA5String` of four characters, the type of the payload,
//! 3. an `IA5String`, its description,
//! 4. an `OCTET STRING`, the payload,
//! 5. optionally an `OCTET STRING`, the key bag of an encrypted payload,
//! 6. optionally a `SEQUENCE` of two `INTEGER`s, the compression of the
//!    payload (1, LZFSE) and its size unpacked.
//!
//! A whole Image4 (`IMG4`) holds the payload as its second element, with its
//! manifest and its restore info after it: the reader takes the payload and
//! reads nothing of the rest.
//!
//! The reader verifies no signature and reads no manifest: that is iBoot's
//! step, and the model does not run iBoot (RA3). It refuses an encrypted
//! payload, a length in a form DER does not have, and an element that runs
//! past its container. Bytes after the outer `SEQUENCE` are not read.
//!
//! [`unwrap`] gives the bytes a file holds for the boot: a 64-bit Mach-O as
//! it is (a kernel file unwrapped with an open tool), else the payload of
//! the container, unpacked when it is an LZFSE stream ([`super::lzfse`]).
//!
//! Sources (`hv/docs/plans/phase-macos-m1/DESIGN.md`): the layout above is
//! *from memory* of public descriptions of Image4 (L2a of the design), and
//! T1, the Asahi page "macOS Kernelcache", for the kernel file as an `IM4P`
//! that an open tool unwraps into a plain Mach-O. No Apple file was read:
//! the tests build their containers in memory from made-up payloads (F1).

use super::lzfse;

/// The DER tags that the reader takes.
const SEQUENCE: u8 = 0x30;
const IA5_STRING: u8 = 0x16;
const OCTET_STRING: u8 = 0x04;
const INTEGER: u8 = 0x02;

/// The compression of field 6 that the reader unpacks: LZFSE.
pub const COMPRESSION_LZFSE: u64 = 1;

/// The most bytes that a payload may unpack to: the largest kernel
/// collection that the boot stage loads.
pub const MAX_UNPACKED: usize = 1 << 30;

/// The compression that field 6 names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Compression {
    pub algorithm: u64,
    pub size: u64,
}

/// An `IM4P` as the reader finds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Im4p<'a> {
    /// The four characters of field 2, such as `krnl` or `trst`.
    pub kind: String,
    pub description: String,
    pub payload: &'a [u8],
    /// Field 5 is there.
    pub encrypted: bool,
    pub compression: Option<Compression>,
}

/// One DER element: its tag and its contents, and the bytes after it.
fn element(bytes: &[u8]) -> Result<(u8, &[u8], &[u8]), String> {
    let (&tag, rest) = bytes
        .split_first()
        .ok_or("the Image4 container ends where an element starts")?;
    let (&first, rest) = rest
        .split_first()
        .ok_or("the Image4 container ends inside the length of an element")?;
    let (length, rest) = match first {
        0..=0x7f => (usize::from(first), rest),
        0x81..=0x84 => {
            let count = usize::from(first & 0x7f);
            if rest.len() < count {
                return Err("the Image4 container ends inside the length of an element".into());
            }
            let (digits, rest) = rest.split_at(count);
            if digits[0] == 0 || (count == 1 && digits[0] < 0x80) {
                return Err(
                    "an Image4 element has a length in a form that DER does not use".into(),
                );
            }
            let length = digits
                .iter()
                .fold(0usize, |value, digit| (value << 8) | usize::from(*digit));
            (length, rest)
        }
        _ => {
            return Err(format!(
                "an Image4 element has the length form {first:#04x}, which the reader does not take"
            ));
        }
    };
    if length > rest.len() {
        return Err(format!(
            "an Image4 element of tag {tag:#04x} has {length:#x} bytes, more than its container"
        ));
    }
    let (contents, after) = rest.split_at(length);
    Ok((tag, contents, after))
}

fn expect<'a>(bytes: &'a [u8], tag: u8, what: &str) -> Result<(&'a [u8], &'a [u8]), String> {
    let (found, contents, after) = element(bytes)?;
    if found != tag {
        return Err(format!(
            "the Image4 container has the tag {found:#04x} where {what} is"
        ));
    }
    Ok((contents, after))
}

fn string<'a>(bytes: &'a [u8], what: &str) -> Result<(String, &'a [u8]), String> {
    let (contents, after) = expect(bytes, IA5_STRING, what)?;
    if !contents.is_ascii() {
        return Err(format!("{what} of the Image4 container is not ASCII"));
    }
    Ok((String::from_utf8_lossy(contents).into_owned(), after))
}

fn integer(bytes: &[u8]) -> Result<(u64, &[u8]), String> {
    let (contents, after) = expect(bytes, INTEGER, "an integer")?;
    if contents.is_empty() || contents.len() > 9 || (contents.len() == 9 && contents[0] != 0) {
        return Err("an integer of the Image4 container is not a 64-bit count".into());
    }
    if contents[0] & 0x80 != 0 {
        return Err("an integer of the Image4 container is negative".into());
    }
    let value = contents
        .iter()
        .fold(0u64, |value, digit| (value << 8) | u64::from(*digit));
    Ok((value, after))
}

/// Read the `IM4P` of `file`, an `IM4P` or an `IMG4` that holds one.
pub fn parse(file: &[u8]) -> Result<Im4p<'_>, String> {
    let (outer, _) = expect(file, SEQUENCE, "the outer SEQUENCE")?;
    let (tag, rest) = string(outer, "the first string")?;
    let body = match tag.as_str() {
        "IM4P" => rest,
        "IMG4" => {
            let (inner, _) = expect(rest, SEQUENCE, "the payload of the IMG4")?;
            let (tag, rest) = string(inner, "the tag of the payload")?;
            if tag != "IM4P" {
                return Err(format!("the payload of the IMG4 is an {tag}, not an IM4P"));
            }
            rest
        }
        other => {
            return Err(format!(
                "the Image4 container is an {other}, not an IM4P or an IMG4"
            ));
        }
    };
    let (kind, rest) = string(body, "the type")?;
    if kind.len() != 4 {
        return Err(format!(
            "the type {kind:?} of the IM4P is not four characters"
        ));
    }
    let (description, rest) = string(rest, "the description")?;
    let (payload, mut rest) = expect(rest, OCTET_STRING, "the payload")?;
    let mut encrypted = false;
    let mut compression = None;
    if let Ok((OCTET_STRING, _, after)) = element(rest) {
        encrypted = true;
        rest = after;
    }
    if !rest.is_empty() {
        let (fields, _) = expect(rest, SEQUENCE, "the compression")?;
        let (algorithm, fields) = integer(fields)?;
        let (size, _) = integer(fields)?;
        compression = Some(Compression { algorithm, size });
    }
    Ok(Im4p {
        kind,
        description,
        payload,
        encrypted,
        compression,
    })
}

/// One DER element of `tag` around `contents`, its length in the shortest
/// form.
fn write_element(tag: u8, contents: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    match contents.len() {
        n @ 0..=0x7f => out.push(n as u8),
        n => {
            let digits: Vec<u8> = (n as u64)
                .to_be_bytes()
                .into_iter()
                .skip_while(|digit| *digit == 0)
                .collect();
            out.push(0x80 | digits.len() as u8);
            out.extend(digits);
        }
    }
    out.extend_from_slice(contents);
    out
}

/// A whole Image4 (`IMG4`) around the payload file `im4p`, with no
/// manifest and no restore info: the `SEQUENCE` of the `IA5String` `IMG4`
/// and the payload's own bytes. `im4p` must be an `IM4P` by itself; bytes
/// after its outer `SEQUENCE` are refused, since the container would not
/// hold them.
pub fn img4(im4p: &[u8]) -> Result<Vec<u8>, String> {
    let (outer, after) = expect(im4p, SEQUENCE, "the outer SEQUENCE")?;
    let (tag, _) = string(outer, "the first string")?;
    if tag != "IM4P" {
        return Err(format!(
            "the file is an {tag}, and an IMG4 is made around an IM4P"
        ));
    }
    if !after.is_empty() {
        return Err(format!(
            "the IM4P has {:#x} bytes after its outer SEQUENCE",
            after.len()
        ));
    }
    parse(im4p)?;
    Ok(write_element(
        SEQUENCE,
        &[write_element(IA5_STRING, b"IMG4").as_slice(), im4p].concat(),
    ))
}

/// What a file of the boot set holds for the boot, and how it was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unwrapped {
    pub bytes: Vec<u8>,
    /// The type of the `IM4P`, or `None` for a plain Mach-O.
    pub kind: Option<String>,
    /// The payload was an LZFSE stream.
    pub unpacked: bool,
}

/// `MH_MAGIC_64`, little-endian, as a kernel file unwrapped with an open
/// tool starts.
const MACHO: [u8; 4] = 0xfeed_facf_u32.to_le_bytes();

/// The bytes that `file` holds for the boot, at most `limit` of them.
pub fn unwrap(file: &[u8], limit: usize) -> Result<Unwrapped, String> {
    if file.starts_with(&MACHO) {
        return Ok(Unwrapped {
            bytes: file.to_vec(),
            kind: None,
            unpacked: false,
        });
    }
    let im4p = parse(file)?;
    if im4p.encrypted {
        return Err(format!(
            "the {} payload is encrypted: the boot stage reads no encrypted payload",
            im4p.kind
        ));
    }
    let stream = im4p.payload.starts_with(lzfse::MAGIC_PREFIX);
    let bytes = match im4p.compression {
        Some(Compression { algorithm, .. }) if algorithm != COMPRESSION_LZFSE => {
            return Err(format!(
                "the {} payload is compressed with the algorithm {algorithm}, not LZFSE (1)",
                im4p.kind
            ));
        }
        Some(Compression { size, .. }) => {
            if !stream {
                return Err(format!(
                    "the {} payload names LZFSE and is no LZFSE stream",
                    im4p.kind
                ));
            }
            let size = usize::try_from(size)
                .ok()
                .filter(|size| *size <= limit)
                .ok_or_else(|| {
                    format!(
                        "the {} payload unpacks to {size:#x} bytes, more than {limit:#x}",
                        im4p.kind
                    )
                })?;
            let bytes = lzfse::decode(im4p.payload, size)?;
            if bytes.len() != size {
                return Err(format!(
                    "the {} payload unpacks to {:#x} bytes, and its container says {size:#x}",
                    im4p.kind,
                    bytes.len()
                ));
            }
            bytes
        }
        None if stream => lzfse::decode(im4p.payload, limit)?,
        None if im4p.payload.starts_with(b"complzss") => {
            return Err(format!(
                "the {} payload is LZSS, which the boot stage does not unpack",
                im4p.kind
            ));
        }
        None => im4p.payload.to_vec(),
    };
    Ok(Unwrapped {
        bytes,
        kind: Some(im4p.kind),
        unpacked: stream,
    })
}

#[cfg(test)]
mod tests;
