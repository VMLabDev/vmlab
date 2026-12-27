//! The command stream's structures (phase asahi GS1, card GZ7 of
//! `hv/docs/plans/phase-asahi/GS1-GPU.md`, GP-b step 1): a reader of the
//! 84 structures of GF11 as a table (`cmdbuf_table.rs`), with a test per
//! structure (`cmdbuf_tests.rs`).
//!
//! A structure is a run of little-endian 32-bit words. A field is a run of
//! bits of it, counted from bit 0 of the first word, and its kind says how
//! the bits read: a number, a flag, an address, an IEEE float of 32 or 16
//! bits, a level of detail in 1/64, or a value of an enumeration. Its
//! modifier says how the number is encoded, as Mesa's genxml defines it
//! (GW2, `genxml/gen_pack.py`, `agx_pack_header.h`, read for facts under
//! D3): `minus(n)` stores the value less `n`, `shr(n)` stores it shifted
//! right by `n`, `log2` stores its base-2 logarithm, and `groups(n)` stores
//! the count of groups of `n`, where 0 is the field's whole range.
//!
//! The reader holds a structure to what Mesa's GL driver emits (GD8): a bit
//! that no field covers must be zero, a field with a fixed value must hold
//! it, and an enumerated field must hold a value that has a name. Any other
//! word is refused by name, and the job that carries it is refused. The
//! exceptions are `UNREAD`, bits no public source names that Apple's
//! driver sets, which the operator let the reader take without reading
//! them, and `NOT_HELD`, a fixed field that driver writes otherwise.

pub use super::cmdbuf_table::*;

/// Bits that no public source names (Mesa's `cmdbuf.xml` at GW2's pin
/// covers no field there) and that the reader takes without reading, each
/// as the structure's name and the bit's number. Mark TR (HM4): a guess
/// one trace supports, the first place to look when a later stage fails.
///
/// - `Cull 2` bit 7: set by Apple's driver in the PPP record of our clear
///   and triangle passes (macos-m1 GPU YC5, G18, run s4). Q2 of the
///   operator, 2026-12-20: ignored.
/// - `Fragment control` bits 20 and 23 (G31): set in the PPP records of the
///   window server's draws (macos-m1 GPU YC10, run r3). Q9 of the operator,
///   2026-12-21, O1: ignored.
/// - `Fragment face` bits 28 to 30 (G38): all three set in the PPP records
///   of the window server's draws (macos-m1 GPU YC10, run s2; YC12, run
///   kyp2). `Fragment face 2` has its `Object type` there, `Fragment face`
///   nothing. Q9 = O1's rule: ignored.
/// - `Fragment face 2` bits 8 to 11 (G42): all four set in the PPP records
///   of the window server's draws (macos-m1 GPU YC12, run kyp2).
///   `Fragment face` has its `Line width` there, `Fragment face 2`
///   nothing. Q9 = O1's rule: ignored.
/// - `Cull 2` bits 3, 8, 10, 13 to 15, 18 to 21 and 25 to 28 (G60): set in
///   the PPP records of the window server's draws of rectangles (macos-m1
///   GPU YC18). Bits 18 up have no name in any public source: Q9 = O1's
///   rule. PowerVR's `STATE_PPP_CTRL` (Mesa's `csbgen/rogue/ppp.xml`),
///   which has bits 5, 9 and 12 where `Cull 2` has them, names the places
///   of the others: 3 `resetbbox`, 8 in `flatshade_vtx`, 10 in `clip_mode`,
///   13 and 14 `gs_output_topology`, 15 `prim_msaa`. Whether they mean that
///   here is not known (both bits of the topology are set, a value that
///   PowerVR does not name). The operator's answer to question 19 takes
///   them in a draw of rectangles, and `draw::check_rectangles` refuses
///   [`RECTANGLE_CULL_2`] in any other.
/// - `CDM Launch Word 1` bit 0 (G381): set in launches of a session of
///   macOS (card #3002, GPU YC26, run c3002f4), below the `Pipeline` of the
///   word. Q9 = O1's rule: ignored.
/// - `CDM Launch Word 1` bit 1 (G444): the same, in a launch of the desktop
///   of macOS (card #3018, GPU YC27, run c3018c1).
/// - `VDM State Vertex Unknown` bit 2 (G2055, card #3484): set in draws of
///   the setup window of 27.3.1 with bits 4 and 5, which Mesa's drivers set
///   for a rasterizer discard, and in no other draw. No public source names
///   it. The reader of the word refuses it without bits 4 and 5.
pub static UNREAD: &[(&str, u32)] = &[
    ("CDM Launch Word 1", 0),
    ("CDM Launch Word 1", 1),
    ("Cull 2", 3),
    ("Cull 2", 7),
    ("Cull 2", 8),
    ("Cull 2", 10),
    ("Cull 2", 13),
    ("Cull 2", 14),
    ("Cull 2", 15),
    ("Cull 2", 18),
    ("Cull 2", 19),
    ("Cull 2", 20),
    ("Cull 2", 21),
    ("Cull 2", 25),
    ("Cull 2", 26),
    ("Cull 2", 27),
    ("Cull 2", 28),
    ("Fragment control", 20),
    ("Fragment control", 23),
    ("Fragment face", 28),
    ("Fragment face", 29),
    ("Fragment face", 30),
    ("Fragment face 2", 8),
    ("Fragment face 2", 9),
    ("Fragment face 2", 10),
    ("Fragment face 2", 11),
    ("VDM State Vertex Unknown", 2),
];

/// The bits of `Cull 2` that are taken unread in a draw of rectangles only
/// (G60, `UNREAD`).
pub const RECTANGLE_CULL_2: &[u32] = &[3, 8, 10, 13, 14, 15];

/// Fields that Mesa's `cmdbuf.xml` fixes and that the reader does not hold
/// to that value, each as the structure's name and the field's. Mark TR
/// (HM4).
///
/// - `Fragment control`'s `Unk 1` (G35): 1 in every word of Mesa's, 0 in
///   the PPP records of the window server's draws (macos-m1 GPU YC10, run
///   q1). No source says what it does. Q10 of the operator, 2026-12-21, O1:
///   both values accepted. A wrong pixel is an accepted risk.
pub static NOT_HELD: &[(&str, &str)] = &[("Fragment control", "Unk 1")];

/// An enumeration: its name, and each value's name.
#[derive(Debug)]
pub struct Enum {
    pub name: &'static str,
    pub values: &'static [(&'static str, u64)],
}

impl Enum {
    /// The name of `value`, if it has one.
    pub fn name_of(&self, value: u64) -> Option<&'static str> {
        self.values
            .iter()
            .find(|(_, v)| *v == value)
            .map(|(name, _)| *name)
    }
}

/// How a field's bits read.
#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Uint,
    Bool,
    Hex,
    Address,
    Float,
    Half,
    Lod,
    Enum(&'static Enum),
}

/// How a field's number is encoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Modifier {
    None,
    Minus(u64),
    Shr(u32),
    Log2,
    Groups(u64),
}

/// A field of a structure.
#[derive(Clone, Copy, Debug)]
pub struct Field {
    pub name: &'static str,
    /// The first bit, counted from bit 0 of the structure's first word.
    pub start: u32,
    /// The width in bits, 1 to 64.
    pub size: u32,
    pub kind: Kind,
    pub modifier: Modifier,
    /// The encoded value the field must hold, if it is fixed.
    pub exact: Option<u64>,
}

impl Field {
    /// The value of the field's encoding `raw`, the modifier undone. A float
    /// gives its bits as an `f32`'s, a level of detail its 1/64 steps.
    pub fn decode(&self, raw: u64) -> u64 {
        match self.modifier {
            Modifier::None => raw,
            Modifier::Minus(n) => raw.wrapping_add(n),
            Modifier::Shr(n) => raw << n,
            Modifier::Log2 => 1u64.checked_shl(raw as u32).unwrap_or(0),
            Modifier::Groups(n) => n * if raw == 0 { 1u64 << self.size } else { raw },
        }
    }

    /// The encoding of `value`, or `None` when the field cannot hold it.
    pub fn encode(&self, value: u64) -> Option<u64> {
        let raw = match self.modifier {
            Modifier::None => value,
            Modifier::Minus(n) => value.checked_sub(n)?,
            Modifier::Shr(n) => {
                if value & ((1u64 << n) - 1) != 0 {
                    return None;
                }
                value >> n
            }
            Modifier::Log2 => {
                if !value.is_power_of_two() {
                    return None;
                }
                u64::from(value.trailing_zeros())
            }
            Modifier::Groups(n) => {
                if value == 0 || !value.is_multiple_of(n) {
                    return None;
                }
                let groups = value / n;
                if groups == 1u64 << self.size {
                    0
                } else {
                    groups
                }
            }
        };
        (raw <= mask(self.size)).then_some(raw)
    }
}

/// A structure of the command stream.
#[derive(Debug)]
pub struct Struct {
    pub name: &'static str,
    /// Its size in bytes.
    pub size: usize,
    pub fields: &'static [Field],
}

/// The low `size` bits.
fn mask(size: u32) -> u64 {
    if size >= 64 {
        u64::MAX
    } else {
        (1u64 << size) - 1
    }
}

/// The `size` bits of `bytes` from bit `start` on. The caller has checked
/// that they are inside `bytes`.
pub fn bits(bytes: &[u8], start: u32, size: u32) -> u64 {
    let first = (start / 8) as usize;
    let shift = start % 8;
    let last = ((start + size).div_ceil(8) as usize).min(bytes.len());
    let mut window = [0u8; 16];
    window[..last - first].copy_from_slice(&bytes[first..last]);
    ((u128::from_le_bytes(window) >> shift) as u64) & mask(size)
}

/// Set the `size` bits of `bytes` from bit `start` on to `value`.
pub fn set_bits(bytes: &mut [u8], start: u32, size: u32, value: u64) {
    for n in 0..size {
        let at = start + n;
        let byte = &mut bytes[(at / 8) as usize];
        let bit = 1u8 << (at % 8);
        if (value >> n) & 1 == 1 {
            *byte |= bit;
        } else {
            *byte &= !bit;
        }
    }
}

impl Struct {
    /// The field named `name`. The names are this module's own, so a
    /// missing one is a mistake of the caller, which the tests catch.
    pub fn field(&self, name: &str) -> &'static Field {
        self.fields
            .iter()
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("the structure {} has no field {name}", self.name))
    }

    /// The bits of the structure that no field covers, one bit per bit.
    pub fn uncovered(&self) -> Vec<u8> {
        let mut out = vec![0xffu8; self.size];
        for f in self.fields {
            for n in f.start..(f.start + f.size).min(self.size as u32 * 8) {
                out[(n / 8) as usize] &= !(1 << (n % 8));
            }
        }
        out
    }

    /// The bits of the structure that `UNREAD` lets through, one bit per bit.
    fn unread(&self) -> Vec<u8> {
        let mut out = vec![0u8; self.size];
        for (name, bit) in UNREAD {
            if *name == self.name && (*bit as usize) < self.size * 8 {
                out[(*bit / 8) as usize] |= 1 << (bit % 8);
            }
        }
        out
    }

    /// Read the structure at the start of `bytes`, held to what Mesa's GL
    /// driver emits (GD8).
    pub fn unpack<'a>(&'static self, bytes: &'a [u8]) -> Result<Unpacked<'a>, String> {
        let Some(bytes) = bytes.get(..self.size) else {
            return Err(format!(
                "a {} of {} bytes where it takes {}",
                self.name,
                bytes.len(),
                self.size
            ));
        };
        let unread = self.unread();
        for (n, (byte, free)) in bytes.iter().zip(self.uncovered()).enumerate() {
            let free = free & !unread[n];
            if byte & free != 0 {
                return Err(format!(
                    "a {} with bits {:#04x} of byte {n} set, which no field has",
                    self.name,
                    byte & free
                ));
            }
        }
        for f in self.fields {
            let raw = bits(bytes, f.start, f.size);
            if let Some(exact) = f.exact
                && raw != exact
                && !NOT_HELD.contains(&(self.name, f.name))
            {
                return Err(format!(
                    "a {} whose {} is {raw:#x}, not {exact:#x}",
                    self.name, f.name
                ));
            }
            if let Kind::Enum(e) = f.kind
                && e.name_of(raw).is_none()
            {
                return Err(format!(
                    "a {} whose {} is {raw:#x}, which has no name in {}",
                    self.name, f.name, e.name
                ));
            }
        }
        Ok(Unpacked { of: self, bytes })
    }

    /// The bytes of the structure with `values` in their fields (the value,
    /// not its encoding), every fixed field at its value and the rest 0.
    /// For the tests and the scenes that stand in for Mesa.
    pub fn pack(&'static self, values: &[(&str, u64)]) -> Vec<u8> {
        let mut out = vec![0u8; self.size];
        for f in self.fields {
            if let Some(exact) = f.exact {
                set_bits(&mut out, f.start, f.size, exact);
            }
        }
        for (name, value) in values {
            let f = self.field(name);
            let raw = f.encode(*value).unwrap_or_else(|| {
                panic!("the field {name} of {} cannot hold {value:#x}", self.name)
            });
            set_bits(&mut out, f.start, f.size, raw);
        }
        out
    }
}

/// A structure that [`Struct::unpack`] accepted.
#[derive(Clone, Copy, Debug)]
pub struct Unpacked<'a> {
    pub of: &'static Struct,
    pub bytes: &'a [u8],
}

impl Unpacked<'_> {
    /// The value of the field `name`, its modifier undone.
    pub fn get(&self, name: &str) -> u64 {
        let f = self.of.field(name);
        f.decode(bits(self.bytes, f.start, f.size))
    }

    /// The field `name` as a flag.
    pub fn flag(&self, name: &str) -> bool {
        self.get(name) != 0
    }

    /// The field `name` as a float: an IEEE float of 32 or 16 bits, or a
    /// level of detail in 1/64.
    pub fn float(&self, name: &str) -> f32 {
        let f = self.of.field(name);
        let raw = bits(self.bytes, f.start, f.size);
        match f.kind {
            Kind::Half => half(raw as u16),
            Kind::Lod => raw as f32 / 64.0,
            _ => f32::from_bits(raw as u32),
        }
    }
}

/// An IEEE half as a float.
pub fn half(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = i32::from((h >> 10) & 0x1f);
    let frac = f32::from(h & 0x3ff);
    sign * match exp {
        0 => frac * (2f32).powi(-24),
        31 if frac == 0.0 => f32::INFINITY,
        31 => f32::NAN,
        _ => (1.0 + frac / 1024.0) * (2f32).powi(exp - 15),
    }
}

/// The structure named `name`, by the genxml's name. A missing one is a
/// mistake of the caller, which the tests catch.
pub fn by_name(name: &str) -> &'static Struct {
    STRUCTS
        .iter()
        .find(|s| s.name == name)
        .unwrap_or_else(|| panic!("no structure {name}"))
}
