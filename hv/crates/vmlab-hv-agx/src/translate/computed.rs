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
//!   it. A key that finds no slot adds one to the word at [`PROBE_LOST`].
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
//! Every image of the table is of one SPIR-V type, the one the sample
//! names, and of [`Computed::Table`]'s class: a program that samples the
//! table as two types is refused by name. The index of an element, and of
//! a sampler of the heap in such a program, is not uniform, so the access
//! and its results are `NonUniform` (`VK_EXT_descriptor_indexing`, GH12).
//!
//! Sources: GW2, Mesa at `mesa-26.3.1`: `vulkan/hk_nir_lower_descriptors.c`
//! (`lower_tex`, the offset of an array element) read for facts under D3,
//! nothing copied.

use super::{Stage, Tx, alu::u64_type, descriptor_set};
use crate::isa::Operand;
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
pub const PROBE_BYTES: u64 = PROBE_SLOTS_AT + 8 * PROBE_SLOTS;
/// The key of a padding entry of the table: no descriptor is there.
pub const EMPTY_KEY: u64 = u64::MAX;

/// How the translation takes a texture at a computed offset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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
const CAP_SAMPLED_IMAGE_ARRAY_NON_UNIFORM_INDEXING: u32 = 5307;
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
        Ok(self.m.emit(op::I_ADD, &w, &[base, off]))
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

    /// Add one to the 32-bit count at byte `at` of the probe's buffer
    /// where `cond` holds.
    fn count_if(&mut self, cond: Id, at: u64) {
        let k = self.m.constant_u64(at);
        let address = self.probe_at(k);
        let then = self.m.id();
        let merge = self.m.id();
        self.m.emit_void(op::SELECTION_MERGE, &[merge, 0]);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[cond, then, merge]);
        self.m.label(then);
        let u = u32_type();
        let ptr = self.host_ptr(address, &u);
        let scope = self.m.constant_u32(SCOPE_DEVICE);
        let relaxed = self.m.constant_u32(0);
        let one = self.m.constant_u32(1);
        self.m
            .emit(OP_ATOMIC_I_ADD, &u, &[ptr, scope, relaxed, one]);
        self.m.emit_void(op::BRANCH, &[merge]);
        self.m.label(merge);
    }

    /// The probe: put `key` into the set of the probe's buffer.
    pub(super) fn probe_key(&mut self, key: Id) {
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
        // A done thread compares with a key no slot holds, so it writes
        // nothing more.
        let never = self.m.constant_u64(EMPTY_KEY);
        let scope = self.m.constant_u32(SCOPE_DEVICE);
        let relaxed = self.m.constant_u32(0);
        let mut done = self.m.constant_bool(false);
        for t in 0..PROBE_TRIES {
            let kt = self.m.constant_u64(t);
            let slot = self.m.emit(op::I_ADD, &w, &[h, kt]);
            let slot = self.m.emit(op::BITWISE_AND, &w, &[slot, mask]);
            let at = self.m.emit(op::I_MUL, &w, &[slot, eight]);
            let at = self.m.emit(op::I_ADD, &w, &[at, slots]);
            let address = self.probe_at(at);
            let ptr = self.host_ptr(address, &w);
            let cmp = self.m.emit(op::SELECT, &w, &[done, never, empty]);
            let old = self.m.emit(
                OP_ATOMIC_COMPARE_EXCHANGE,
                &w,
                &[ptr, scope, relaxed, relaxed, key, cmp],
            );
            let was_empty = self.m.emit(op::I_EQUAL, &b, &[old, empty]);
            let was_key = self.m.emit(op::I_EQUAL, &b, &[old, key]);
            let here = self.m.emit(op::LOGICAL_OR, &b, &[was_empty, was_key]);
            done = self.m.emit(op::LOGICAL_OR, &b, &[done, here]);
        }
        let lost = self.m.emit(op::LOGICAL_NOT, &b, &[done]);
        self.count_if(lost, PROBE_LOST);
    }

    /// The push word of the table's keys, or of the probe's buffer: after
    /// the address table in a draw's shader, after the words of a kernel
    /// in a kernel (GZ28v).
    fn computed_word(&mut self, probe: bool) -> Id {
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
        let eight = self.m.constant_u32(8);
        let key_at = |t: &mut Self, i: Id| {
            let off = t.m.emit(op::I_MUL, &u, &[i, eight]);
            let off = t.m.emit(op::U_CONVERT, &w, &[off]);
            let at = t.m.emit(op::I_ADD, &w, &[keys, off]);
            t.device_load(at, &w, 8)
        };
        let mut pos = self.m.constant_u32(0);
        let mut half = entries / 2;
        while half > 0 {
            let k = self.m.constant_u32(half);
            let cand = self.m.emit(op::I_ADD, &u, &[pos, k]);
            let v = key_at(self, cand);
            let take = self.m.emit(op::U_LESS_THAN_EQUAL, &b, &[v, key]);
            pos = self.m.emit(op::SELECT, &u, &[take, cand, pos]);
            half /= 2;
        }
        let v = key_at(self, pos);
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

    /// Count a miss of the table (GX16) where `hit` does not hold.
    pub(super) fn count_miss(&mut self, hit: Id) {
        let miss = self.m.emit(op::LOGICAL_NOT, &Type::Bool, &[hit]);
        self.count_if(miss, PROBE_MISSES);
    }

    /// Mark an index into an array of descriptors as not uniform.
    pub(super) fn non_uniform(&mut self, id: Id) {
        self.m.capability(CAP_SHADER_NON_UNIFORM);
        self.m.extension("SPV_EXT_descriptor_indexing");
        self.m.decorate(id, DEC_NON_UNIFORM, &[]);
    }

    /// The image of element `index` of the table's array of `images`
    /// images of type `t`, declared at its first use.
    pub(super) fn table_image(&mut self, t: &Type, images: u32, index: Id) -> Result<Id, String> {
        let var = match &self.table {
            Some((v, known)) if known == t => *v,
            Some(_) => {
                return Err("the table of computed textures sampled as two kinds of image".into());
            }
            None => {
                let images = images.max(1);
                if images > MAX_TABLE_IMAGES {
                    return Err(format!(
                        "a table of {images} images, outside 1 to {MAX_TABLE_IMAGES}"
                    ));
                }
                if let Type::Image { dim, arrayed, .. } = t
                    && *dim == num::DIM_CUBE
                    && *arrayed
                {
                    self.m.capability(num::CAP_SAMPLED_CUBE_ARRAY);
                }
                self.m
                    .capability(CAP_SAMPLED_IMAGE_ARRAY_NON_UNIFORM_INDEXING);
                let array_t = Type::Array(Box::new(t.clone()), images);
                let v = self.m.variable(num::SC_UNIFORM_CONSTANT, &array_t);
                self.m
                    .decorate(v, num::DEC_DESCRIPTOR_SET, &[descriptor_set(self.stage)]);
                self.m.decorate(v, num::DEC_BINDING, &[TABLE_BINDING]);
                self.table = Some((v, t.clone()));
                self.iface.table_images = images;
                if let Type::Image {
                    dim,
                    depth,
                    arrayed,
                    ms,
                    ..
                } = t
                {
                    let class = match self.bindings.computed {
                        super::Computed::Table { class, .. } => class,
                        _ => super::Class::Float,
                    };
                    self.iface.table_image = Some(super::Image {
                        slot: super::MEMORY_SLOT,
                        binding: TABLE_BINDING,
                        class,
                        ms: *ms,
                        dim: *dim,
                        arrayed: *arrayed,
                        depth: *depth,
                    });
                }
                v
            }
        };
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
        self.found.has_computed() && matches!(self.stage, Stage::Fragment | Stage::Vertex)
    }
}

#[cfg(test)]
#[path = "computed_tests.rs"]
mod tests;
