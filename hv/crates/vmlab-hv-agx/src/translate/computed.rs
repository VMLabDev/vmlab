//! Textures at an offset that the thread computes: rungs 2 and 3 of GD18
//! (asahi GZ24, GS3 GP-j, `hv/docs/plans/phase-asahi/GS1-GPU.md`).
//!
//! A sample in the memory form whose offset no trace knows (class D of
//! `GZ21-REPORT.md`: an array of textures indexed by a value of the
//! thread) takes its descriptor from guest memory at the uniform base
//! plus that offset. The model cannot read that descriptor before the
//! draw, so a draw of such a program runs twice:
//!
//! - **The probe** ([`Computed::Probe`]): the same program with every
//!   store, atomic, tile write and image write left out. Each such sample
//!   puts its **key**, the GPU address of the descriptor (the base plus
//!   the offset), into a set in a host buffer, and gives zero. The set is
//!   [`PROBE_SLOTS`] 64-bit slots at [`PROBE_SLOTS_AT`] of the buffer
//!   whose device address is the push word [`PUSH_PROBE`], open addressed
//!   with [`PROBE_TRIES`] tries and a 64-bit compare and exchange from an
//!   empty slot (0), so each key is in it once however many threads reach
//!   it. A thread reads a slot before that, and one that finds its key there
//!   writes nothing. A key that finds no slot adds one to the word at [`PROBE_LOST`].
//! - **The table** ([`Computed::Table`]): the renderer reads the set,
//!   reads each descriptor, makes or finds its host copy (GD4), and gives
//!   the real draw an array of those images at [`TABLE_BINDING`] and a
//!   sorted array of their keys at the push word [`PUSH_LOOKUP`], the
//!   image of key `i` being element `i`, padded with [`EMPTY_KEY`] to
//!   [`table_entries`]. The sample finds its key by a binary search of
//!   fixed steps (straight code), and samples that element.
//! - **Rung 3, refused** (GX16): a key that the table does not hold (a
//!   program whose texture choice depends on its own stores, or a key the
//!   probe lost) samples zero and adds one to the word at [`PROBE_MISSES`],
//!   which the renderer reads after the draw, counts, and logs by name.
//!
//! The table is keyed by the descriptor's address, not by the address of
//! the image in it as GD18 says: the table is made for one draw from that
//! draw's probe, the address names the 24 bytes the renderer reads, and
//! two descriptors of one image with two formats or views stay two host
//! copies. So the shader reads no descriptor itself.
//!
//! GZ31z: each computed sample puts its key with its **tag** in bits 40
//! to 57 ([`key_tag`], 55 before GZ33b): the stage, the part and the
//! offset of the sample.
//! The guest's user-space GPU addresses use 39 bits (`uat::VA_BITS`).
//! Since GZ33b, the tag stores the offset in 15 bits in units of two
//! bytes, covering the full 64 KiB of a part ([`TAG_PART_BYTES`]).
//! The renderer reads the class of each tag's textures from their
//! descriptors ([`Bindings::table_classes`](super::Bindings)), and the
//! sample takes its keys' elements as an image of that class and of the
//! type the sample names. The module declares one array of each image
//! type it samples, all at [`TABLE_BINDING`] and of one length (aliased
//! descriptors, as `VK_EXT_descriptor_indexing` allows), and tells the
//! renderer the type of each tag ([`TableTag`]), so element `i` is a view
//! of the type of key `i`'s tag. One table so holds textures of several
//! classes and image types; a descriptor that two samples of two types
//! read is two keys, and two elements. One sample whose keys are of two
//! classes is still refused by name. The index of an element, and of a
//! sampler of the heap in such a program, is not uniform, so the access
//! and its results are `NonUniform` (`VK_EXT_descriptor_indexing`, GH12).
//!
//! Sources: GW2, Mesa at `mesa-26.3.1`: `vulkan/hk_nir_lower_descriptors.c`
//! (`lower_tex`, the offset of an array element) read for facts under D3,
//! nothing copied.

use super::{Stage, Tx, alu::u64_type, descriptor_set};
use crate::isa::{Instr, Kind, Op, Operand};
use crate::spirv::{Id, Type, num, op, u32_type};

/// The push words of a module with a computed texture: after the address
/// table and the zero bytes, the device address of the sorted keys of the
/// table and that of the probe's buffer.
pub const PUSH_LOOKUP: u32 = 16;
pub const PUSH_PROBE: u32 = 24;
pub const COMPUTED_PUSH_BYTES: u32 = 32;
/// The binding of the array of the table's images: element `i` is
/// reported by the executor as binding `TABLE_BINDING + i`.
pub const TABLE_BINDING: u32 = 8192;
/// GZ28v: the binding of the array of the table's samplers, the host
/// samplers of the sampler descriptors that a preamble copies from an
/// offset it computes: element `i` is reported by the executor as
/// binding `SAMPLER_TABLE_BINDING + i`.
pub const SAMPLER_TABLE_BINDING: u32 = 12288;
/// GZ28v: the bit that marks the key of a sampler descriptor (8 bytes) in
/// the probe's set and the table, beside the keys of texture descriptors
/// (24 bytes). A GPU address has 48 bits, so no texture's key has it, and
/// the sorted keys hold the textures first and then the samplers.
pub const SAMPLER_KEY: u64 = 1 << 63;
/// GZ28v: the push words of a kernel with a computed texture, after
/// [`KERNEL_PUSH_BYTES`](super::KERNEL_PUSH_BYTES)'s earlier words: the
/// device address of the sorted keys of the table and that of the
/// probe's buffer.
pub const PUSH_KERNEL_LOOKUP: u32 = 72;
pub const PUSH_KERNEL_PROBE: u32 = 80;
/// The most images a table holds (GR8, GH12).
pub const MAX_TABLE_IMAGES: u32 = 4096;
/// The probe's buffer: the misses of the real draw (a 32-bit count), the
/// keys the probe lost (a 32-bit count), then the slots of the set.
pub const PROBE_MISSES: u64 = 0;
pub const PROBE_LOST: u64 = 4;
pub const PROBE_SLOTS_AT: u64 = 8;
pub const PROBE_SLOTS: u64 = 8192;
pub const PROBE_TRIES: u64 = 8;
/// The places of a shader that put a key from which on its threads note their
/// keys ([`Noted`]).
const NOTED_PLACES: usize = 8;
/// The most keys that a thread notes.
const MOST_NOTED: u32 = 256;

/// The keys that a thread puts into the set of the probe's buffer at its end
/// (card #3687).
///
/// The code that puts one key is about 100 words with a loop and an atomic
/// operation. A long shader of macOS 27.3.1 had it at each of 71 samples,
/// which was a fourth of the work of the host's compiler (G1613). Its threads
/// write each key into an array of their own, and one loop at the end puts
/// them. A thread that ends before that is over its budget of steps, and its
/// job is refused.
#[derive(Default)]
pub(super) struct Noted {
    /// How often a place at this point of the shader can run in a thread, 0 for
    /// a shader whose threads note nothing.
    pub(super) passes: u32,
    /// The keys that the places so far can put.
    room: u32,
    /// The array of the keys and their count.
    vars: Option<(Id, Id)>,
}
pub const PROBE_BYTES: u64 = PROBE_SLOTS_AT + 8 * PROBE_SLOTS;
/// The key of a padding entry of the table: no descriptor is there.
pub const EMPTY_KEY: u64 = u64::MAX;

/// GZ31z: the first bit of a key's tag, and its width: a texture's key
/// is the descriptor's address (below bit 40) and the tag of the sample
/// that reads it. GZ33b (Q3 of GZ32t): 18 bits, 40 to 57, so the offset
/// reaches the 64 KiB of a part that the model reads
/// (`background::MAX_CODE` of the device), not 16 KiB.
const TAG_SHIFT: u32 = 40;
const TAG_MASK: u64 = 0x3_ffff;
/// The tag of a key (GZ31z): the stage, the part and the offset of the
/// sample that put it.
pub type Tag = u32;
/// The tag's bits for a vertex shader's sample, a preamble's, and the
/// `imgw` of a PBE descriptor (U3 of GZ31t), and the bytes of a part whose
/// samples take a tag (the offset in half words in the 15 bits below).
const TAG_VERTEX: Tag = 1 << 17;
const TAG_PREAMBLE: Tag = 1 << 16;
const TAG_PBE: Tag = 1 << 15;
const TAG_HALVES: Tag = TAG_PBE - 1;
pub const TAG_PART_BYTES: usize = 2 << 15;
/// The first slot of the images by address of the PBE descriptors of a
/// table ([`Bindings::computed_pbes`](super::Bindings)), and the most of
/// them.
pub const COMPUTED_PBE_SLOT: u32 = 1024;
pub const MAX_COMPUTED_PBES: u32 = 64;
/// GZ32g: the first slot of the images by address of the textures of a
/// table that a load reads and the program writes
/// ([`Bindings::computed_loads`](super::Bindings)), and the most of them.
pub const COMPUTED_LOAD_SLOT: u32 = COMPUTED_PBE_SLOT + MAX_COMPUTED_PBES;
pub const MAX_COMPUTED_LOADS: u32 = 64;

/// The tag of a texture's key (GZ31z): which sample put it.
pub fn key_tag(key: u64) -> Tag {
    ((key >> TAG_SHIFT) & TAG_MASK) as Tag
}

/// GZ33b (Q3 of GZ32t): whether the sample of `tag` is a vertex shader's.
/// The table of a draw is one for both of its programs, so a program finds
/// in it the keys of the other, which it never samples.
pub fn tag_is_vertex(tag: Tag) -> bool {
    tag & TAG_VERTEX != 0
}

/// GZ31z: whether a key is a PBE descriptor's, which an `imgw` at an
/// offset the program computes put (U3 of GZ31t): 32 bytes, read as a PBE
/// descriptor, an image by address, and not in the sorted keys.
pub fn key_is_pbe(key: u64) -> bool {
    key & SAMPLER_KEY == 0 && key_tag(key) & TAG_PBE != 0
}

/// The address of the descriptor of a key, without its tag,
/// [`BELOW_ZERO_KEY`] or [`SAMPLER_KEY`].
pub fn key_address(key: u64) -> u64 {
    key & ((1 << TAG_SHIFT) - 1)
}

/// GZ32t (Q2 of GZ32o): the bit that marks a key whose 32-bit offset is
/// below zero as a signed number, which no descriptor of a set has: the
/// key is 2^32 past the base, not below it. The probe of a program that
/// computes the offset from what it loads at a computed offset gives such
/// a key, because the probe's load gave zero (`accum |= temp - d`, then
/// `[accum + i]`, of `descriptorset_random`'s `dynindexed` and
/// `runtimesize`): rung 3 of GD18 (GX16), which the renderer refuses by
/// name before it reads the table ([`below_zero`]). Bits 58 to 62 of a
/// key are above its tag and below [`SAMPLER_KEY`]; GZ33b moved it from
/// bit 56 to 62 when the tag took bits 56 and 57.
pub const BELOW_ZERO_KEY: u64 = 1 << 62;

/// Card #3483: the bit that marks the address of a function in the probe's
/// set: the 32-bit value of the register of a `call_reg` of a kernel or
/// (G2210) of a fragment shader, beside
/// the keys of descriptors. [`CALL_MISSED`] marks one that is not among the
/// functions that the program was made with ([`crate::calls::place`]).
pub const CALL_KEY: u64 = 1 << 61;
pub const CALL_MISSED: u64 = 1 << 32;

/// GZ32t: whether a key's 32-bit offset was below zero ([`BELOW_ZERO_KEY`]).
pub fn key_below_zero(key: u64) -> bool {
    key & BELOW_ZERO_KEY != 0
}

/// GZ32t: where the sample of `tag` is, in words: the byte of its part,
/// the part, and the vertex shader where the tag says so.
pub fn tag_place(tag: Tag) -> String {
    let part = if tag & TAG_PREAMBLE != 0 {
        "the preamble"
    } else {
        "the main part"
    };
    let stage = if tag & TAG_VERTEX != 0 {
        " of the vertex shader"
    } else {
        ""
    };
    let what = if tag & TAG_PBE != 0 {
        "the imgw"
    } else {
        "the sample"
    };
    format!("{what} at byte {} of {part}{stage}", (tag & TAG_HALVES) * 2)
}

/// GZ32t (Q2 of GZ32o): the refusal of a probe's keys of which one or more
/// has an offset below zero ([`BELOW_ZERO_KEY`]), named for rung 3 and the
/// load its offset came from, or `None`. The renderer asks it before it
/// reads a descriptor of the table.
pub fn below_zero(keys: &[u64]) -> Option<String> {
    let first = keys.iter().copied().find(|k| key_below_zero(*k))?;
    let count = keys.iter().filter(|k| key_below_zero(**k)).count();
    Some(format!(
        "rung 3 of GD18 (GX16): {count} key(s) at a 32-bit descriptor offset below zero, the first {:#x} of {}: an offset the program computes from a value it loaded at a computed offset, which the probe loads as zero (the real draw loads what the descriptor holds), so the probe's keys are not the draw's; the table is not read",
        key_address(first),
        tag_place(key_tag(first)),
    ))
}

/// The image type a computed sample of `tag` takes its elements as
/// (GZ31z), and whether it is a load (`rw`) of a storage image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TableTag {
    pub tag: Tag,
    pub image: super::Image,
    pub load: bool,
}

/// How the translation takes a texture at a computed offset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Computed {
    /// Refused by name: the renderer has not run the probe.
    #[default]
    Refused,
    /// The probe form of the program.
    Probe,
    /// The real draw, with a table of `images` host images of `class`
    /// and `samplers` host samplers (GZ28v): the sorted keys hold the
    /// `images` keys of textures, then the `samplers` keys of samplers.
    /// The arrays have at least one element each.
    Table {
        images: u32,
        samplers: u32,
        class: super::Class,
    },
}

/// The entries of the sorted keys of a table of `images` images: the
/// next power of two, at least one.
pub fn table_entries(images: u32) -> u32 {
    images.max(1).next_power_of_two()
}

/// The slot of the probe's set where the search for `key` starts.
pub fn probe_slot(key: u64) -> u64 {
    let lo = ((key >> 3) as u32) ^ ((key >> 35) as u32);
    u64::from(lo.wrapping_mul(0x9e37_79b1) >> (32 - PROBE_SLOTS.trailing_zeros()))
}

const SC_PHYSICAL_STORAGE_BUFFER: u32 = 5349;
const OP_CONVERT_U_TO_PTR: u16 = 120;
const OP_ATOMIC_COMPARE_EXCHANGE: u16 = 230;
const OP_ATOMIC_I_ADD: u16 = 234;
const SCOPE_DEVICE: u32 = 1;
const CAP_INT64_ATOMICS: u32 = 12;
const CAP_SHADER_NON_UNIFORM: u32 = 5301;
pub(super) const CAP_SAMPLED_IMAGE_ARRAY_NON_UNIFORM_INDEXING: u32 = 5307;
const DEC_NON_UNIFORM: u32 = 5300;

/// Where a computed sample's key comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum KeyFrom {
    /// The memory form: the uniform pair at this half plus the sample's
    /// offset register (GZ24).
    Memory(u16),
    /// A texture state slot that a state store filled at an offset the
    /// preamble computes: the key the store kept (GZ28v).
    Slot(u32),
}

impl Tx<'_> {
    /// The key of a computed sample whose texture operand is `texture`.
    pub(super) fn key_of(&mut self, from: KeyFrom, texture: &Operand) -> Result<Id, String> {
        match from {
            KeyFrom::Memory(base) => self.computed_key(base, texture),
            KeyFrom::Slot(ts) => self.slot_key(false, ts),
        }
    }

    /// GZ31z: the tag of the sample being translated: the stage, the part
    /// and its offset.
    pub(super) fn sample_tag(&self) -> Result<Tag, String> {
        // A sample of a function is the one of its first copy.
        let at = match self.first_places.get(&self.current) {
            Some(first) if !self.in_preamble => *first,
            _ => self.current,
        };
        if at >= TAG_PART_BYTES || !at.is_multiple_of(2) {
            return Err(format!(
                "a sample at a computed offset at byte {at} of its part, past the {TAG_PART_BYTES} a key's tag holds"
            ));
        }
        let mut tag = (at / 2) as Tag;
        if self.stage == Stage::Vertex {
            tag |= TAG_VERTEX;
        }
        if self.in_preamble {
            tag |= TAG_PREAMBLE;
        }
        Ok(tag)
    }

    /// The key of a computed sample with the tag of the sample (GZ31z).
    pub(super) fn tagged_key(
        &mut self,
        from: KeyFrom,
        texture: &Operand,
    ) -> Result<(Id, Tag), String> {
        let key = self.key_of(from, texture)?;
        let tag = self.sample_tag()?;
        Ok((self.with_tag(key, tag), tag))
    }

    /// `key` with `tag` in its bits 40 to 57.
    fn with_tag(&mut self, key: Id, tag: Tag) -> Id {
        let bits = self.m.constant_u64(u64::from(tag) << TAG_SHIFT);
        self.m.emit(op::BITWISE_OR, &u64_type(), &[key, bits])
    }

    /// GZ31z (U3 of GZ31t): an `imgw` whose PBE descriptor is at the base
    /// in the uniform pair at `base` plus the offset in `offset`, which the
    /// program computes. The probe puts its key; the real draw writes the
    /// image by address of the key the renderer read
    /// ([`Bindings::computed_pbes`](super::Bindings)), each a selection on
    /// the key, which is uniform where the preamble computed the offset,
    /// and counts a miss where no key is the thread's (GX16).
    /// GZ32b (V10 of GZ31v): so is an `imgw` through a state slot that a
    /// state store filled at an offset the preamble computes
    /// ([`KeyFrom::Slot`]), by the key the store kept: the 24 bytes the
    /// store copied are the PBE descriptor the renderer reads at the key.
    pub(super) fn imgw_computed(
        &mut self,
        from: KeyFrom,
        operand: &Operand,
        mut write: impl FnMut(&mut Self, &super::AddressImage) -> Result<(), String>,
    ) -> Result<(), String> {
        let tag = self.sample_tag()? | TAG_PBE;
        let key = self.key_of(from, operand)?;
        let key = self.with_tag(key, tag);
        match self.bindings.computed {
            Computed::Refused => Err(
                "a PBE descriptor at an offset the program computes, and the draw ran no probe"
                    .into(),
            ),
            Computed::Probe => {
                self.probe_key(key);
                Ok(())
            }
            Computed::Table { .. } => {
                let mine: Vec<(u64, u32)> = self
                    .bindings
                    .computed_pbes
                    .iter()
                    .filter(|(k, _)| key_tag(*k) == tag)
                    .copied()
                    .collect();
                let b = Type::Bool;
                let mut hit = self.m.constant_bool(false);
                for (k, slot) in mine {
                    let img = self.address_image(slot).ok_or_else(|| {
                        format!("the PBE descriptor of key {k:#x} has no image by address")
                    })?;
                    let want = self.m.constant_u64(k);
                    let here = self.m.emit(op::I_EQUAL, &b, &[key, want]);
                    hit = self.m.emit(op::LOGICAL_OR, &b, &[hit, here]);
                    let then = self.m.id();
                    let merge = self.m.id();
                    self.m.emit_void(op::SELECTION_MERGE, &[merge, 0]);
                    self.m
                        .emit_void(op::BRANCH_CONDITIONAL, &[here, then, merge]);
                    self.m.label(then);
                    write(self, &img)?;
                    self.m.emit_void(op::BRANCH, &[merge]);
                    self.m.label(merge);
                }
                self.count_miss(hit, key);
                Ok(())
            }
        }
    }

    /// GZ32g (N1 of GZ31t): the texel of a load (`rw`) at a computed
    /// offset whose key is `key`, of the sample of `tag`: `texel`, the
    /// fetch of the table's host copy, except where the key is one the
    /// renderer names by address ([`Bindings::computed_loads`](super::Bindings)),
    /// whose texel is read from guest memory, as GZ28e loads a slot the
    /// draw names, so the load sees what the program wrote before it.
    /// Each is a selection on the key; the lookup of the table counted
    /// the miss of a key it does not hold.
    pub(super) fn load_computed_by_address(
        &mut self,
        ins: &crate::isa::Instr,
        key: Id,
        tag: Tag,
        class: super::Class,
        texel: Id,
    ) -> Result<Id, String> {
        let mine: Vec<(u64, u32)> = self
            .bindings
            .computed_loads
            .iter()
            .filter(|(k, _)| key_tag(*k) == tag)
            .copied()
            .collect();
        if mine.is_empty() {
            return Ok(texel);
        }
        let s = self.image_load_shape(ins)?;
        let t = super::vec4(class);
        let var = self.m.variable(num::SC_PRIVATE, &t);
        self.m.emit_void(op::STORE, &[var, texel]);
        let b = Type::Bool;
        for (k, slot) in mine {
            let img = self.address_image(slot).ok_or_else(|| {
                format!("the loaded texture of key {k:#x} has no image by address")
            })?;
            if img.format.class() != class {
                return Err(format!(
                    "the loaded texture of key {k:#x} by address is of the class {:?}, and the load of {class:?}",
                    img.format.class()
                ));
            }
            let want = self.m.constant_u64(k);
            let here = self.m.emit(op::I_EQUAL, &b, &[key, want]);
            let then = self.m.id();
            let merge = self.m.id();
            self.m.emit_void(op::SELECTION_MERGE, &[merge, 0]);
            self.m
                .emit_void(op::BRANCH_CONDITIONAL, &[here, then, merge]);
            self.m.label(then);
            let (read, _) = self.texel_by_address(&img, &ins.srcs[3], s)?;
            self.m.emit_void(op::STORE, &[var, read]);
            self.m.emit_void(op::BRANCH, &[merge]);
            self.m.label(merge);
        }
        Ok(self.m.emit(op::LOAD, &t, &[var]))
    }

    /// The class of the textures of a computed sample's tag (GZ31z).
    pub(super) fn tag_class(&self, tag: Tag) -> super::Class {
        let fallback = match self.bindings.computed {
            Computed::Table { class, .. } => class,
            _ => super::Class::Float,
        };
        self.bindings
            .table_classes
            .iter()
            .find(|(t, _)| *t == tag)
            .map_or(fallback, |(_, c)| *c)
    }

    /// The key of a computed sample: the 64-bit base in the uniform pair
    /// at `base` plus the offset register.
    pub(super) fn computed_key(&mut self, base: u16, offset: &Operand) -> Result<Id, String> {
        let w = u64_type();
        let pair = Operand {
            kind: crate::isa::Kind::Uniform,
            value: i64::from(base),
            size: 64,
            count: 1,
            ..*offset
        };
        let base = self.read_wide(&pair).ok_or("descriptor base")?;
        let off = self.read_wide(offset).ok_or("descriptor offset")?;
        let key = self.m.emit(op::I_ADD, &w, &[base, off]);
        if offset.size != 32 || offset.sx {
            return Ok(key);
        }
        // GZ32t: bit 31 of a 32-bit offset moved to [`BELOW_ZERO_KEY`].
        let sign = self.m.constant_u64(1 << 31);
        let sign = self.m.emit(op::BITWISE_AND, &w, &[off, sign]);
        let up = self
            .m
            .constant_u64(u64::from(BELOW_ZERO_KEY.trailing_zeros() - 31));
        let flag = self.m.emit(op::SHIFT_LEFT_LOGICAL, &w, &[sign, up]);
        Ok(self.m.emit(op::BITWISE_OR, &w, &[key, flag]))
    }

    /// A pointer of `t` at the device address `at`.
    fn host_ptr(&mut self, at: Id, t: &Type) -> Id {
        let ty = Type::Pointer(SC_PHYSICAL_STORAGE_BUFFER, Box::new(t.clone()));
        self.m.emit(OP_CONVERT_U_TO_PTR, &ty, &[at])
    }

    /// The device address of byte `k` of the probe's buffer.
    fn probe_at(&mut self, k: Id) -> Id {
        let probe = self.computed_word(true);
        self.m.emit(op::I_ADD, &u64_type(), &[probe, k])
    }

    /// What `then` emits, in a block that runs where `cond` holds.
    pub(super) fn where_true(&mut self, cond: Id, then: impl FnOnce(&mut Self)) {
        let yes = self.m.id();
        let merge = self.m.id();
        self.m.emit_void(op::SELECTION_MERGE, &[merge, 0]);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[cond, yes, merge]);
        self.m.label(yes);
        then(self);
        self.m.emit_void(op::BRANCH, &[merge]);
        self.m.label(merge);
    }

    /// Add `n` to the 32-bit count at byte `at` of the probe's buffer.
    fn count(&mut self, at: u64, n: Id) {
        let k = self.m.constant_u64(at);
        let address = self.probe_at(k);
        let u = u32_type();
        let ptr = self.host_ptr(address, &u);
        let scope = self.m.constant_u32(SCOPE_DEVICE);
        let relaxed = self.m.constant_u32(0);
        self.m.emit(OP_ATOMIC_I_ADD, &u, &[ptr, scope, relaxed, n]);
    }

    /// The probe form of a fragment shader ends the threads of the quads that
    /// the mask at [`Interface::probe_word`](super::Interface) leaves out
    /// ([`PROBE_QUADS`](super::PROBE_QUADS), [`PROBE_BLOCKS`](super::PROBE_BLOCKS)).
    pub(super) fn leave_out_quads(&mut self) {
        let Some(word) = self.iface.probe_word else {
            return;
        };
        let u = u32_type();
        let word = self.m.constant_u32(word);
        let word = self.ubo_word(word);
        let [eight, bits] = [8, 0xff].map(|k| self.m.constant_u32(k));
        let mask = self.m.emit(op::BITWISE_AND, &u, &[word, bits]);
        let one = self.m.constant_u32(1);
        let shift = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[word, eight]);
        let shift = self.m.emit(op::I_ADD, &u, &[shift, one]);
        let three = self.m.constant_u32(3);
        let [column, row] = [0, 1].map(|c| {
            let pixel = self.pixel(c);
            self.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[pixel, shift])
        });
        let row = self.m.emit(op::I_MUL, &u, &[row, three]);
        let quad = self.m.emit(op::I_ADD, &u, &[column, row]);
        let quad = self.m.emit(op::BITWISE_AND, &u, &[quad, mask]);
        let zero = self.m.constant_u32(0);
        let out = self.m.emit(op::I_NOT_EQUAL, &Type::Bool, &[quad, zero]);
        let then = self.m.id();
        let merge = self.m.id();
        self.m.emit_void(op::SELECTION_MERGE, &[merge, 0]);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[out, then, merge]);
        self.m.label(then);
        self.m.emit_void(op::RETURN, &[]);
        self.m.label(merge);
    }

    /// The probe: put `key` into the set of the probe's buffer. An invocation
    /// past the global size puts none: its registers are no thread's (O5 of
    /// card #3483).
    ///
    /// The threads of a draw have few keys between them, so nearly every thread
    /// finds its own in the set, and a read tells it. Each compare and exchange
    /// takes its slot from all other threads of the device: with one for every
    /// try of every thread, the probe of one draw over 424 by 424 pixels took up to
    /// 1560 ms for a draw of 0.7 ms (G2511).
    pub(super) fn probe_key(&mut self, key: Id) {
        if self.takes_note() {
            return self.note_key(key, None);
        }
        self.in_grid(|tx| tx.put_key(key));
    }

    /// Whether the threads of this shader note their keys: a fragment shader
    /// with many places that put one. See [`Noted`].
    pub(super) fn note_keys(&mut self, main: &[Instr]) {
        let puts = match self.bindings.computed {
            Computed::Probe => true,
            Computed::Table { .. } => self.bindings.missed_keys,
            Computed::Refused => false,
        };
        if self.stage != Stage::Fragment || !puts {
            return;
        }
        let places = main
            .iter()
            .filter(|ins| matches!(ins.op, Op::Smpf | Op::Smpi))
            .filter(|ins| {
                let texture = ins.srcs[1];
                self.found.computed.contains_key(&(false, ins.offset))
                    || texture.kind == Kind::Ts
                        && self.found.computed_slot(false, texture.value as u32)
            })
            .count();
        if places >= NOTED_PLACES {
            self.noted.passes = 1;
        }
    }

    /// Whether the key of the place being translated is noted. A place in a loop
    /// of the program may put more keys than the array holds.
    fn takes_note(&self) -> bool {
        let room = self.noted.room.checked_add(self.noted.passes);
        self.noted.passes > 0 && self.loops == 0 && room.is_some_and(|r| r <= MOST_NOTED)
    }

    /// Note `key`, to be put at the end of the thread, where `miss` holds. With
    /// no branch: the key goes to the first free place, which stays free on a
    /// hit.
    fn note_key(&mut self, key: Id, miss: Option<Id>) {
        let (u, w) = (u32_type(), u64_type());
        let (keys, count) = match self.noted.vars {
            Some(vars) => vars,
            None => {
                let zero = self.m.constant_u32(0);
                let vars = (self.m.id(), self.m.variable_init(num::SC_PRIVATE, &u, zero));
                self.noted.vars = Some(vars);
                vars
            }
        };
        self.noted.room += self.noted.passes;
        let n = self.m.emit(op::LOAD, &u, &[count]);
        let t = Type::Pointer(num::SC_PRIVATE, Box::new(w));
        let place = self.m.emit(op::ACCESS_CHAIN, &t, &[keys, n]);
        self.m.emit_void(op::STORE, &[place, key]);
        let mut more = self.m.constant_u32(1);
        if let Some(miss) = miss {
            let zero = self.m.constant_u32(0);
            more = self.m.emit(op::SELECT, &u, &[miss, more, zero]);
        }
        let next = self.m.emit(op::I_ADD, &u, &[n, more]);
        self.m.emit_void(op::STORE, &[count, next]);
    }

    /// The end of a thread: put the keys that it noted, in their order.
    pub(super) fn put_noted_keys(&mut self) {
        let Some((keys, count)) = self.noted.vars else {
            return;
        };
        let (u, w) = (u32_type(), u64_type());
        let array = Type::Array(Box::new(w.clone()), self.noted.room);
        self.m.variable_as(keys, num::SC_PRIVATE, &array);
        let at = self.m.variable(num::SC_PRIVATE, &u);
        let zero = self.m.constant_u32(0);
        let one = self.m.constant_u32(1);
        self.m.emit_void(op::STORE, &[at, zero]);
        let noted = self.m.emit(op::LOAD, &u, &[count]);
        if self.bindings.computed != Computed::Probe {
            // Each noted key of the real form is a miss.
            let some = self.m.emit(op::I_NOT_EQUAL, &Type::Bool, &[noted, zero]);
            self.where_true(some, |tx| tx.count(PROBE_MISSES, noted));
        }
        let [header, check, body, latch, merge] = [(); 5].map(|()| self.m.id());
        self.m.emit_void(op::BRANCH, &[header]);
        self.m.label(header);
        self.m
            .emit_void(op::LOOP_MERGE, &[merge, latch, num::LOOP_DONT_UNROLL]);
        self.m.emit_void(op::BRANCH, &[check]);
        self.m.label(check);
        let i = self.m.emit(op::LOAD, &u, &[at]);
        let more = self.m.emit(op::U_LESS_THAN, &Type::Bool, &[i, noted]);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[more, body, merge]);
        self.m.label(body);
        let t = Type::Pointer(num::SC_PRIVATE, Box::new(w.clone()));
        let place = self.m.emit(op::ACCESS_CHAIN, &t, &[keys, i]);
        let key = self.m.emit(op::LOAD, &w, &[place]);
        self.put_key(key);
        self.m.emit_void(op::BRANCH, &[latch]);
        self.m.label(latch);
        let next = self.m.emit(op::I_ADD, &u, &[i, one]);
        self.m.emit_void(op::STORE, &[at, next]);
        self.m.emit_void(op::BRANCH, &[header]);
        self.m.label(merge);
    }

    fn put_key(&mut self, key: Id) {
        self.m.capability(CAP_INT64_ATOMICS);
        let w = u64_type();
        let u = u32_type();
        let b = Type::Bool;
        // The first slot, as `probe_slot` computes it.
        let k3 = self.m.constant_u64(3);
        let k35 = self.m.constant_u64(35);
        let lo = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &w, &[key, k3]);
        let lo = self.m.emit(op::U_CONVERT, &u, &[lo]);
        let hi = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &w, &[key, k35]);
        let hi = self.m.emit(op::U_CONVERT, &u, &[hi]);
        let h = self.m.emit(op::BITWISE_XOR, &u, &[lo, hi]);
        let golden = self.m.constant_u32(0x9e37_79b1);
        let h = self.m.emit(op::I_MUL, &u, &[h, golden]);
        let shift = self.m.constant_u32(32 - PROBE_SLOTS.trailing_zeros());
        let h = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[h, shift]);
        let h = self.m.emit(op::U_CONVERT, &w, &[h]);
        let mask = self.m.constant_u64(PROBE_SLOTS - 1);
        let eight = self.m.constant_u64(8);
        let slots = self.m.constant_u64(PROBE_SLOTS_AT);
        let empty = self.m.constant_u64(0);
        let scope = self.m.constant_u32(SCOPE_DEVICE);
        let relaxed = self.m.constant_u32(0);
        // The tries are a loop, which the host is asked not to unroll: a shader
        // has this code at each sample of a computed texture, and written out
        // the tries were a fourth of the work of the host's compiler (card
        // #3687). A thread whose key is there leaves after the read.
        let zero = self.m.constant_u64(0);
        let one = self.m.constant_u64(1);
        let tries = self.m.constant_u64(PROBE_TRIES);
        let counter = self.m.variable(num::SC_PRIVATE, &w);
        self.m.emit_void(op::STORE, &[counter, zero]);
        let [header, body, store, latch, merge] = [(); 5].map(|()| self.m.id());
        self.m.emit_void(op::BRANCH, &[header]);
        self.m.label(header);
        self.m
            .emit_void(op::LOOP_MERGE, &[merge, latch, num::LOOP_DONT_UNROLL]);
        self.m.emit_void(op::BRANCH, &[body]);
        self.m.label(body);
        let t = self.m.emit(op::LOAD, &w, &[counter]);
        let slot = self.m.emit(op::I_ADD, &w, &[h, t]);
        let slot = self.m.emit(op::BITWISE_AND, &w, &[slot, mask]);
        let at = self.m.emit(op::I_MUL, &w, &[slot, eight]);
        let at = self.m.emit(op::I_ADD, &w, &[at, slots]);
        let address = self.probe_at(at);
        let ptr = self.host_ptr(address, &w);
        let seen = self.m.emit(
            op::LOAD,
            &w,
            &[ptr, super::kernel::MEMORY_ACCESS_VOLATILE_ALIGNED, 8],
        );
        let there = self.m.emit(op::I_EQUAL, &b, &[seen, key]);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[there, merge, store]);
        self.m.label(store);
        let old = self.m.emit(
            OP_ATOMIC_COMPARE_EXCHANGE,
            &w,
            &[ptr, scope, relaxed, relaxed, key, empty],
        );
        let free = self.m.emit(op::I_EQUAL, &b, &[old, empty]);
        let there = self.m.emit(op::I_EQUAL, &b, &[old, key]);
        let put = self.m.emit(op::LOGICAL_OR, &b, &[free, there]);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[put, merge, latch]);
        self.m.label(latch);
        let next = self.m.emit(op::I_ADD, &w, &[t, one]);
        self.m.emit_void(op::STORE, &[counter, next]);
        let more = self.m.emit(op::U_LESS_THAN, &b, &[next, tries]);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[more, header, merge]);
        self.m.label(merge);
        // Every try found the key of another texture.
        let t = self.m.emit(op::LOAD, &w, &[counter]);
        let lost = self.m.emit(op::I_EQUAL, &b, &[t, tries]);
        let one = self.m.constant_u32(1);
        self.where_true(lost, |tx| tx.count(PROBE_LOST, one));
    }

    /// Card #3483: a mark of a call through a register ([`crate::calls`]).
    /// The probe puts the address that the thread calls, and none for an
    /// invocation past the global size, whose registers are no thread's. In the real form,
    /// and in the probe, a thread that calls no function of the program ends:
    /// the real form then has the job refused.
    pub(super) fn call_mark(&mut self, ins: &Instr, mark: u32) -> Result<(), String> {
        let to = self.read(&ins.srcs[0], 0, false).ok_or("register")?;
        let missed = mark == crate::calls::MARK_NONE;
        if self.bindings.computed == Computed::Probe {
            let w = u64_type();
            let to = self.m.emit(op::U_CONVERT, &w, &[to]);
            let bits = CALL_KEY | if missed { CALL_MISSED } else { 0 };
            let bits = self.m.constant_u64(bits);
            let key = self.m.emit(op::BITWISE_OR, &w, &[to, bits]);
            self.probe_key(key);
        }
        if missed {
            self.uncalled(self.bindings.computed != Computed::Probe, to);
        }
        Ok(())
    }

    /// Whether `ins` is the mark of a call for which the probe of a draw also
    /// puts the functions of the thread's neighbours into the set, and for which
    /// the real form checks them (card #3652): its probe need not have run in
    /// this quad.
    ///
    /// Stores and atomics of a helper invocation do nothing (Vulkan), and yet it
    /// runs the function that it calls: the gradients of its quad read what
    /// it computes there. So its quad names that function for it. In a loop
    /// the threads of a quad need not share their passes, and a swap
    /// between them is not defined: there each thread names its own.
    pub(super) fn names_neighbours(&self, ins: &Instr) -> bool {
        (self.names_calls || self.call_check)
            && self.loops == 0
            && ins.op == Op::CallReg
            && ins.modifier(crate::calls::MARK) == Some(crate::calls::MARK_CALL)
    }

    /// The functions that the other three threads of the quad call at the mark
    /// `ins`, for the set of a probe, or for the status word of a real draw where
    /// the program was made without one: 0 for a thread that is not active, and
    /// else the address with bit 0 set. An odd address is no function's, and only
    /// its own thread names it.
    pub(super) fn neighbour_calls(&mut self, ins: &Instr) -> Result<(), String> {
        let (u, w, b) = (u32_type(), u64_type(), Type::Bool);
        let to = self.read(&ins.srcs[0], 0, false).ok_or("register")?;
        let exec = self.exec.expect("a call through a register has the flag");
        let active = self.m.emit(op::LOAD, &b, &[exec]);
        let zero = self.m.constant_u32(0);
        let one = self.m.constant_u32(1);
        let odd = self.m.emit(op::BITWISE_AND, &u, &[to, one]);
        let even = self.m.emit(op::I_EQUAL, &b, &[odd, zero]);
        let named = self.m.emit(op::LOGICAL_AND, &b, &[active, even]);
        let marked = self.m.emit(op::BITWISE_OR, &u, &[to, one]);
        let own = self.m.emit(op::SELECT, &u, &[named, marked, zero]);
        for lane in 1..=3 {
            let other = self.swap_in_quad(own, lane);
            let calls = self.m.emit(op::I_NOT_EQUAL, &b, &[other, zero]);
            let differs = self.m.emit(op::I_NOT_EQUAL, &b, &[other, own]);
            let puts = self.m.emit(op::LOGICAL_AND, &b, &[calls, differs]);
            let end = self.when(puts);
            let address = self.m.emit(op::BITWISE_XOR, &u, &[other, one]);
            if self.names_calls {
                let address = self.m.emit(op::U_CONVERT, &w, &[address]);
                let bits = self.m.constant_u64(CALL_KEY);
                let key = self.m.emit(op::BITWISE_OR, &w, &[address, bits]);
                self.probe_key(key);
            } else {
                let made = self.made_with(address);
                let missed = self.m.emit(op::LOGICAL_NOT, &b, &[made]);
                self.where_true(missed, |tx| tx.set_call_status(address));
            }
            self.close(end);
        }
        Ok(())
    }

    /// Whether the program was made with the function at `address`.
    fn made_with(&mut self, address: Id) -> Id {
        let b = Type::Bool;
        let mut made = self.m.constant_bool(false);
        for (n, at) in self.called.clone().into_iter().enumerate() {
            // One that no call reaches.
            if at == 0 {
                continue;
            }
            let at = match self.iface.call_words {
                Some((first, _)) => {
                    let word = self.m.constant_u32(first + n as u32);
                    self.ubo_word(word)
                }
                None => self.m.constant_u32(at),
            };
            let this = self.m.emit(op::I_EQUAL, &b, &[address, at]);
            made = self.m.emit(op::LOGICAL_OR, &b, &[made, this]);
        }
        made
    }

    /// The push word of the table's keys, or of the probe's buffer: after
    /// the address table in a draw's shader, after the words of a kernel
    /// in a kernel (GZ28v).
    pub(super) fn computed_word(&mut self, probe: bool) -> Id {
        let at = match (self.stage == Stage::Kernel, probe) {
            (true, true) => PUSH_KERNEL_PROBE,
            (true, false) => PUSH_KERNEL_LOOKUP,
            (false, true) => PUSH_PROBE,
            (false, false) => PUSH_LOOKUP,
        };
        self.push_word(at)
    }

    /// The element of the table that holds `key`, and whether it does: a
    /// search of fixed steps of the sorted keys at [`PUSH_LOOKUP`]. The
    /// keys hold `images` keys of textures and then `samplers` keys of
    /// samplers (GZ28v); a texture's element is its place among the
    /// first, a sampler's (`sampler`) its place among the second.
    pub(super) fn table_lookup(
        &mut self,
        key: Id,
        images: u32,
        samplers: u32,
        sampler: bool,
    ) -> (Id, Id) {
        let w = u64_type();
        let u = u32_type();
        let b = Type::Bool;
        let keys = self.computed_word(false);
        let entries = table_entries(images + samplers);
        // The search goes by the address of the entry, so that a step is one
        // addition of a constant: a shader has the search at each sample of a
        // computed texture (card #3687).
        let mut at = keys;
        let mut half = entries / 2;
        while half > 0 {
            let k = self.m.constant_u64(u64::from(8 * half));
            let cand = self.m.emit(op::I_ADD, &w, &[at, k]);
            let v = self.device_load(cand, &w, 8);
            let take = self.m.emit(op::U_LESS_THAN_EQUAL, &b, &[v, key]);
            at = self.m.emit(op::SELECT, &w, &[take, cand, at]);
            half /= 2;
        }
        let v = self.device_load(at, &w, 8);
        let bytes = self.m.emit(op::I_SUB, &w, &[at, keys]);
        let bytes = self.m.emit(op::U_CONVERT, &u, &[bytes]);
        let three = self.m.constant_u32(3);
        let pos = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[bytes, three]);
        let hit = self.m.emit(op::I_EQUAL, &b, &[v, key]);
        // The element among its kind; outside its kind, element 0, and no
        // hit. A padding entry holds no element.
        let (first, count) = if sampler {
            (images, samplers)
        } else {
            (0, images)
        };
        let first_id = self.m.constant_u32(first);
        let index = self.m.emit(op::I_SUB, &u, &[pos, first_id]);
        let below = self.m.emit(op::U_LESS_THAN, &b, &[pos, first_id]);
        let last = self.m.constant_u32(count.max(1) - 1);
        let past = self.m.emit(op::U_GREATER_THAN, &b, &[index, last]);
        let outside = self.m.emit(op::LOGICAL_OR, &b, &[below, past]);
        let zero = self.m.constant_u32(0);
        let index = self.m.emit(op::SELECT, &u, &[outside, zero, index]);
        let hit = {
            let inside = self.m.emit(op::LOGICAL_NOT, &b, &[outside]);
            let hit = self.m.emit(op::LOGICAL_AND, &b, &[hit, inside]);
            if count == 0 {
                self.m.constant_bool(false)
            } else {
                hit
            }
        };
        (index, hit)
    }

    /// Count a miss of the table (GX16) where `hit` does not hold. The probe
    /// has no key of an invocation past the global size, so none counts.
    ///
    /// G2395 (card #3597): with [`Bindings::missed_keys`](super::Bindings) the
    /// key goes into the set too, as the probe's does, so that the renderer
    /// can put it into the table and draw again.
    pub(super) fn count_miss(&mut self, hit: Id, key: Id) {
        let miss = self.m.emit(op::LOGICAL_NOT, &Type::Bool, &[hit]);
        if self.takes_note() {
            return self.note_key(key, Some(miss));
        }
        let put = self.bindings.missed_keys;
        self.in_grid(|tx| {
            tx.where_true(miss, |tx| {
                let one = tx.m.constant_u32(1);
                tx.count(PROBE_MISSES, one);
                if put {
                    tx.put_key(key);
                }
            });
        });
    }

    /// Mark an index into an array of descriptors as not uniform.
    pub(super) fn non_uniform(&mut self, id: Id) {
        self.m.capability(CAP_SHADER_NON_UNIFORM);
        self.m.extension("SPV_EXT_descriptor_indexing");
        self.m.decorate(id, DEC_NON_UNIFORM, &[]);
    }

    /// The image of element `index` of the table's array of `images`
    /// images of type `t`, of the class `class`, declared at its first use
    /// (GZ24); GZ31z: an array of each type, each at [`TABLE_BINDING`],
    /// and the type of the sample's `tag` told to the renderer.
    pub(super) fn table_image(
        &mut self,
        t: &Type,
        images: u32,
        index: Id,
        tag: Tag,
        class: super::Class,
        load: bool,
    ) -> Result<Id, String> {
        let images = images.max(1);
        let Type::Image {
            dim,
            depth,
            arrayed,
            ms,
            ..
        } = t
        else {
            return Err("a table of no image type".into());
        };
        let image = super::Image {
            slot: super::MEMORY_SLOT,
            binding: TABLE_BINDING,
            class,
            ms: *ms,
            dim: *dim,
            arrayed: *arrayed,
            depth: *depth,
        };
        let var = match self.table.iter().find(|(known, _)| known == t) {
            Some((_, v)) => *v,
            None => {
                if images > MAX_TABLE_IMAGES {
                    return Err(format!(
                        "a table of {images} images, outside 1 to {MAX_TABLE_IMAGES}"
                    ));
                }
                if *dim == num::DIM_CUBE && *arrayed {
                    self.m.capability(num::CAP_SAMPLED_CUBE_ARRAY);
                }
                self.m
                    .capability(CAP_SAMPLED_IMAGE_ARRAY_NON_UNIFORM_INDEXING);
                let array_t = Type::Array(Box::new(t.clone()), images);
                let v = self.m.variable(num::SC_UNIFORM_CONSTANT, &array_t);
                self.m
                    .decorate(v, num::DEC_DESCRIPTOR_SET, &[descriptor_set(self.stage)]);
                self.m.decorate(v, num::DEC_BINDING, &[TABLE_BINDING]);
                self.table.push((t.clone(), v));
                self.iface.table_images = images;
                if self.iface.table_image.is_none() {
                    self.iface.table_image = Some(image);
                }
                v
            }
        };
        match self.iface.table_tags.iter_mut().find(|u| u.tag == tag) {
            Some(u) if u.image != image => {
                return Err("one sample at a computed offset as two kinds of image".into());
            }
            Some(u) => u.load |= load,
            None => self.iface.table_tags.push(TableTag { tag, image, load }),
        }
        let ptr_t = Type::Pointer(num::SC_UNIFORM_CONSTANT, Box::new(t.clone()));
        let ptr = self.m.emit(op::ACCESS_CHAIN, &ptr_t, &[var, index]);
        self.non_uniform(ptr);
        let image = self.m.emit(op::LOAD, t, &[ptr]);
        self.non_uniform(image);
        Ok(image)
    }

    /// The sampler of element `index` of the table's array of `samplers`
    /// samplers, declared at its first use (GZ28v).
    pub(super) fn table_sampler(&mut self, samplers: u32, index: Id) -> Result<Id, String> {
        let n = samplers.max(1);
        if n > MAX_TABLE_IMAGES {
            return Err(format!(
                "a table of {n} samplers, outside 1 to {MAX_TABLE_IMAGES}"
            ));
        }
        let var = match self.sampler_table {
            Some(v) => v,
            None => {
                self.m
                    .capability(CAP_SAMPLED_IMAGE_ARRAY_NON_UNIFORM_INDEXING);
                let array_t = Type::Array(Box::new(Type::Sampler), n);
                let v = self.m.variable(num::SC_UNIFORM_CONSTANT, &array_t);
                self.m
                    .decorate(v, num::DEC_DESCRIPTOR_SET, &[descriptor_set(self.stage)]);
                self.m
                    .decorate(v, num::DEC_BINDING, &[SAMPLER_TABLE_BINDING]);
                self.sampler_table = Some(v);
                self.iface.table_samplers = n;
                v
            }
        };
        let ptr_t = Type::Pointer(num::SC_UNIFORM_CONSTANT, Box::new(Type::Sampler));
        let ptr = self.m.emit(op::ACCESS_CHAIN, &ptr_t, &[var, index]);
        self.non_uniform(ptr);
        let smp = self.m.emit(op::LOAD, &Type::Sampler, &[ptr]);
        self.non_uniform(smp);
        Ok(smp)
    }

    /// GZ28v: a state store whose offset the preamble computes keeps its
    /// key, the base in the uniform pair at `base` plus the offset, with
    /// [`SAMPLER_KEY`] for a sampler, in a variable of its slot, which the
    /// samples of the slot read as a computed sample's key.
    pub(super) fn store_slot_key(
        &mut self,
        sampler: bool,
        slot: u32,
        base: u16,
        offset: &Operand,
    ) -> Result<(), String> {
        let w = u64_type();
        let mut key = self.computed_key(base, offset)?;
        if sampler {
            let tag = self.m.constant_u64(SAMPLER_KEY);
            key = self.m.emit(op::BITWISE_OR, &w, &[key, tag]);
        }
        let var = match self.slot_keys.get(&(sampler, slot)) {
            Some(v) => *v,
            None => {
                let v = self.m.variable(num::SC_PRIVATE, &w);
                self.slot_keys.insert((sampler, slot), v);
                v
            }
        };
        self.m.emit_void(op::STORE, &[var, key]);
        Ok(())
    }

    /// The key that the state store of `slot` kept (GZ28v).
    pub(super) fn slot_key(&mut self, sampler: bool, slot: u32) -> Result<Id, String> {
        let var = *self
            .slot_keys
            .get(&(sampler, slot))
            .ok_or("a sample of a state slot whose computed state store has not run")?;
        Ok(self.m.emit(op::LOAD, &u64_type(), &[var]))
    }

    /// Whether the module takes the push words of a computed texture.
    pub(super) fn takes_computed_push(&self) -> bool {
        self.names_calls
            || self.found.has_computed() && matches!(self.stage, Stage::Fragment | Stage::Vertex)
    }
}

#[cfg(test)]
#[path = "computed_tests.rs"]
mod tests;
