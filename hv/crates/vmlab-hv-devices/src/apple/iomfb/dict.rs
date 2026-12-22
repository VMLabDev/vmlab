//! The serializer of the DCP's dictionaries (card Z25, I6 step 2): the
//! format whose first word is `0xd3`, in which the DCP hands the AP its
//! `TimingElements` and `DisplayAttributes`.
//!
//! Sources: W5 at `asahi-7.3.4-2`, `drivers/gpu/drm/apple/parser.c` (the
//! header word, the six types and their numbers, the tag of a 24-bit size,
//! a 5-bit type, two bits that must be zero and a last bit, every tag
//! aligned to four bytes, a dictionary's size counting its pairs and an
//! array's its items, a 64-bit integer after its tag, a string and a blob
//! of `size` bytes, a bool whose size is its value). Read for facts under
//! D3, nothing copied. The parser reads neither the last bit nor the size
//! of an integer's tag: we set the bit on the last item of a container and
//! on the outermost value (mark D).
//!
//! The size of an integer's tag is its width in bits (stop G103, card
//! #2957). Source: T3, the open XNU of macOS 13.5 (`xnu-8796.141.3`),
//! `libkern/c++/OSSerializeBinary.cpp`, read for facts under MD2: the same
//! header word and types, and a number read back is cut to that width. We
//! write 64 for every number. With an 8 there macOS kept the low byte of
//! each size of a mode.

/// The first word of a serialized dictionary.
pub const HEADER: u32 = 0xd3;

/// The types of a tag.
pub const TYPE_DICTIONARY: u32 = 1;
pub const TYPE_ARRAY: u32 = 2;
pub const TYPE_INT64: u32 = 4;
pub const TYPE_STRING: u32 = 9;
pub const TYPE_BLOB: u32 = 10;
pub const TYPE_BOOL: u32 = 11;

/// The bit of a tag that marks the last item.
pub const LAST: u32 = 1 << 31;
/// The size in an integer's tag: its width in bits.
pub const INT64_BITS: usize = 64;
/// The largest size a tag holds.
pub const MAX_SIZE: usize = (1 << 24) - 1;

/// A value of the format.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// Pairs of a key and a value, in this order.
    Dictionary(Vec<(String, Value)>),
    Array(Vec<Value>),
    Int(i64),
    String(String),
    Blob(Vec<u8>),
    Bool(bool),
}

impl Value {
    /// A dictionary from pairs.
    pub fn dict<'a>(pairs: impl IntoIterator<Item = (&'a str, Value)>) -> Self {
        Value::Dictionary(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
    }
}

/// Whether a dictionary or an array anywhere in `value` ends in an empty
/// one.
pub fn ends_in_an_empty_one(value: &Value) -> bool {
    let empty = |v: &Value| match v {
        Value::Dictionary(pairs) => pairs.is_empty(),
        Value::Array(items) => items.is_empty(),
        _ => false,
    };
    let within = |items: &[&Value]| {
        items.last().is_some_and(|last| empty(last))
            || items.iter().any(|item| ends_in_an_empty_one(item))
    };
    match value {
        Value::Dictionary(pairs) => within(&pairs.iter().map(|(_, v)| v).collect::<Vec<_>>()),
        Value::Array(items) => within(&items.iter().collect::<Vec<_>>()),
        _ => false,
    }
}

/// `value` serialized, behind the header word. No dictionary or array in
/// it may end in an empty one: the 13.5 driver answers `D128` with false
/// for such a value, and takes it with the empty one in another place
/// (card #2973, mark TR).
pub fn serialize(value: &Value) -> Vec<u8> {
    debug_assert!(!ends_in_an_empty_one(value), "{value:?}");
    let mut out = HEADER.to_le_bytes().to_vec();
    write(&mut out, value, true);
    out
}

fn tag(out: &mut Vec<u8>, kind: u32, size: usize, last: bool) {
    assert!(size <= MAX_SIZE, "a size of {size} does not fit a tag");
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
    let word = size as u32 | (kind << 24) | if last { LAST } else { 0 };
    out.extend_from_slice(&word.to_le_bytes());
}

fn string(out: &mut Vec<u8>, s: &str, last: bool) {
    tag(out, TYPE_STRING, s.len(), last);
    out.extend_from_slice(s.as_bytes());
}

fn write(out: &mut Vec<u8>, value: &Value, last: bool) {
    match value {
        Value::Dictionary(pairs) => {
            tag(out, TYPE_DICTIONARY, pairs.len(), last);
            for (n, (key, value)) in pairs.iter().enumerate() {
                let final_pair = n + 1 == pairs.len();
                string(out, key, false);
                write(out, value, final_pair);
            }
        }
        Value::Array(items) => {
            tag(out, TYPE_ARRAY, items.len(), last);
            for (n, item) in items.iter().enumerate() {
                write(out, item, n + 1 == items.len());
            }
        }
        Value::Int(v) => {
            tag(out, TYPE_INT64, INT64_BITS, last);
            out.extend_from_slice(&v.to_le_bytes());
        }
        Value::String(s) => string(out, s, last),
        Value::Blob(bytes) => {
            tag(out, TYPE_BLOB, bytes.len(), last);
            out.extend_from_slice(bytes);
        }
        Value::Bool(b) => tag(out, TYPE_BOOL, usize::from(*b), last),
    }
}

/// The letters of the second format, the one a dictionary argument of an
/// IOMFB callback is in (stop D11 of YC7b). Source: m1n1, `proxyclient/
/// m1n1/fw/common.py`, class `OSObject` (read for facts): one letter per
/// value and no header word, no alignment and no last bit. A dictionary is
/// its letter, a 32-bit count of pairs and the pairs, each a key and a
/// value. A number is its letter and 64 bits. A string is its letter, a
/// 32-bit length, the bytes and one zero byte. The 13.5 driver reads the
/// first byte of the argument and refuses the header word of the first
/// format there (mark TR).
pub const LETTER_DICTIONARY: u8 = b'd';
pub const LETTER_NUMBER: u8 = b'n';
pub const LETTER_STRING: u8 = b's';

/// `value` in the format of letters. `None` when it holds a type the
/// source names no letter for: an array, a blob or a bool.
pub fn letters(value: &Value) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    write_letters(&mut out, value)?;
    Some(out)
}

fn letter_string(out: &mut Vec<u8>, s: &str) {
    out.push(LETTER_STRING);
    out.extend_from_slice(&(s.len() as u32).to_le_bytes());
    out.extend_from_slice(s.as_bytes());
    out.push(0);
}

fn write_letters(out: &mut Vec<u8>, value: &Value) -> Option<()> {
    match value {
        Value::Dictionary(pairs) => {
            out.push(LETTER_DICTIONARY);
            out.extend_from_slice(&(pairs.len() as u32).to_le_bytes());
            for (key, value) in pairs {
                letter_string(out, key);
                write_letters(out, value)?;
            }
        }
        Value::Int(v) => {
            out.push(LETTER_NUMBER);
            out.extend_from_slice(&v.to_le_bytes());
        }
        Value::String(s) => letter_string(out, s),
        Value::Array(_) | Value::Blob(_) | Value::Bool(_) => return None,
    }
    Some(())
}
