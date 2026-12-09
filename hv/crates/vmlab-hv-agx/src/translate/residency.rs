//! The sparse forms of `smpf` and `smpi` (phase asahi GS3, GZ27b of
//! `hv/docs/plans/phase-asahi/GS1-GPU.md`, GP-m, GD20): the residency code
//! of a sample of a texture with sparse residency.
//!
//! With `sparse` set, the chip writes a residency code in the register
//! element after the four components (`agx_expand_tex_to` with no mask in
//! Mesa's `agx_compile.c`), 0 for resident and 1 in bit 0 for not
//! (`agx_nir_lower_texture.c`: "residency flags are inverted from NIR").
//! The host image of a sparse texture is the copy of GD20, with zero where
//! no page is bound, and has no residency of its own, so the code comes
//! from a **residency block**: the codes of `Pages::residency` of the
//! renderer, one bit for each tile of each level and layer, with a header
//! that says where the tiles of a level are. The block of each texture
//! slot that a program samples in the sparse form is a part of the uniform
//! buffer, [`RESIDENCY_WORDS`] words after the uniform registers, so it
//! needs no descriptor of its own: the renderer appends it to the words of
//! the uniform registers (GD20 named a small host image; an image cannot
//! carry the tile size of each level, which the lookup needs).
//!
//! The block, in 32-bit words:
//!
//! - word 0: the levels of the view in bits 0 to 7 and its layers in bits
//!   16 to 31; no level means a texture that is not sparse, whose every
//!   code is 0;
//! - for each level `l` below [`RESIDENCY_LEVELS`], four words at
//!   `1 + 4 l`: the level's first code, the tiles across and down (low and
//!   high halves), the tile in texels across and down, and the level in
//!   texels across and down;
//! - from word [`RESIDENCY_HEADER`], the codes: code `i` is bit `i % 32` of
//!   word `RESIDENCY_HEADER + i / 32`, level by level, layer by layer,
//!   rows of tiles.
//!
//! The lookup ([`lookup`], and the same in SPIR-V in `sample.rs`) takes
//! the level nearest the sample's level of detail (the explicit level, or
//! the one its gradients give at level 0's size with the bias added and
//! the minimum applied; level 0 for a gather) clamped to the view's, the
//! texel that holds the coordinate clamped to the level, and the layer
//! clamped to the view's. It does not follow the sampler: a linear filter
//! that reaches into a neighbouring tile or level, the sampler's own bias
//! and its level clamp are not looked up (the first approximation of GD20,
//! for GZ27c's baseline to measure).

use super::Tx;
use crate::spirv::{Id, Type, num, op, u32_type};

/// The words of the block of one texture slot.
pub const RESIDENCY_WORDS: u32 = 1024;
/// The levels a block describes: every level of an image of up to 32,768
/// texels a side.
pub const RESIDENCY_LEVELS: u32 = 16;
/// The words of the header: word 0 and four for each level.
pub const RESIDENCY_HEADER: u32 = 1 + 4 * RESIDENCY_LEVELS;
/// The most codes of one block (GR8): 30,688 tiles.
pub const RESIDENCY_CODES: u32 = (RESIDENCY_WORDS - RESIDENCY_HEADER) * 32;
/// The most texture slots one program samples in the sparse form (GR8).
pub const MAX_RESIDENCY_SLOTS: usize = 8;

/// The block of a texture slot in the uniform buffer: the slot and the
/// index of the block's first word among the buffer's words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResidencyBlock {
    pub slot: u32,
    pub word: u32,
}

/// One level of a residency block, in the view's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResidencyLevel {
    /// Tiles across and down.
    pub across: u32,
    pub down: u32,
    /// The tile in texels.
    pub tile: (u32, u32),
    /// The level in texels.
    pub size: (u32, u32),
}

/// The block of a texture with sparse residency: `levels` of the view,
/// each with `layers` layers, and the codes, level by level, layer by
/// layer, rows of tiles, 0 resident and 1 not (`Pages::residency` of the
/// renderer). Refused (GR8): more levels than [`RESIDENCY_LEVELS`], more
/// codes than [`RESIDENCY_CODES`], codes that are not as many as the
/// levels' tiles, and a number past its field.
pub fn encode(levels: &[ResidencyLevel], layers: u32, codes: &[u8]) -> Result<Vec<u32>, String> {
    if levels.is_empty() || levels.len() > RESIDENCY_LEVELS as usize {
        return Err(format!(
            "a sparse texture of {} levels, where a residency block holds 1 to {RESIDENCY_LEVELS}",
            levels.len()
        ));
    }
    if layers == 0 || layers > 0xffff {
        return Err(format!("a sparse texture of {layers} layers"));
    }
    let mut out = vec![0u32; RESIDENCY_WORDS as usize];
    out[0] = levels.len() as u32 | (layers << 16);
    let mut first = 0u64;
    for (l, lv) in levels.iter().enumerate() {
        let fields = [
            lv.across, lv.down, lv.tile.0, lv.tile.1, lv.size.0, lv.size.1,
        ];
        if fields.iter().any(|&f| f == 0 || f > 0xffff) {
            return Err(format!("level {l} of a sparse texture: {lv:?}"));
        }
        let at = 1 + 4 * l;
        out[at] = first as u32;
        out[at + 1] = lv.across | (lv.down << 16);
        out[at + 2] = lv.tile.0 | (lv.tile.1 << 16);
        out[at + 3] = lv.size.0 | (lv.size.1 << 16);
        first += u64::from(lv.across) * u64::from(lv.down) * u64::from(layers);
    }
    if first > u64::from(RESIDENCY_CODES) {
        return Err(format!(
            "a sparse texture of {first} tiles, past the {RESIDENCY_CODES} of a residency block (GR8)"
        ));
    }
    if codes.len() as u64 != first {
        return Err(format!("{} residency codes for {first} tiles", codes.len()));
    }
    for (i, &c) in codes.iter().enumerate() {
        if c & 1 != 0 {
            out[RESIDENCY_HEADER as usize + i / 32] |= 1 << (i % 32);
        }
    }
    Ok(out)
}

/// The code the sparse form gives at level `level`, layer `layer` and
/// texel (`x`, `y`), each clamped to the view, from `block`
/// ([`RESIDENCY_WORDS`] words): what the SPIR-V of `sample.rs` computes,
/// for the tests and the renderer's.
pub fn lookup(block: &[u32], level: u32, layer: u32, x: u32, y: u32) -> u32 {
    let word = |i: u32| block.get(i as usize).copied().unwrap_or(0);
    let levels = word(0) & 0xff;
    if levels == 0 {
        return 0;
    }
    let layers = (word(0) >> 16).max(1);
    let l = level.min(levels - 1).min(RESIDENCY_LEVELS - 1);
    let h = 1 + 4 * l;
    let (first, tiles, tile, size) = (word(h), word(h + 1), word(h + 2), word(h + 3));
    let half = |w: u32, hi: bool| {
        if hi {
            (w >> 16).max(1)
        } else {
            (w & 0xffff).max(1)
        }
    };
    let x = x.min(half(size, false) - 1);
    let y = y.min(half(size, true) - 1);
    let tx = (x / half(tile, false)).min(half(tiles, false) - 1);
    let ty = (y / half(tile, true)).min(half(tiles, true) - 1);
    let z = layer.min(layers - 1);
    let i = first
        .wrapping_add(
            (z.wrapping_mul(half(tiles, true)).wrapping_add(ty)).wrapping_mul(half(tiles, false)),
        )
        .wrapping_add(tx)
        .min(RESIDENCY_CODES - 1);
    (word(RESIDENCY_HEADER + i / 32) >> (i % 32)) & 1
}

/// The level of detail a sparse lookup takes.
pub(super) enum Lod {
    /// A level as a 32-bit unsigned value (a fetch).
    Level(Id),
    /// A level of detail as a float (an explicit level).
    Float(Id),
    /// The gradients of the coordinate in x and in y, a bias and a
    /// minimum level, each a float.
    Grad(Vec<Id>, Vec<Id>, Option<Id>, Option<Id>),
}

/// Where a sparse lookup reads: its level, the coordinate (floats in the
/// image's 0 to 1 of a sample, or texels of a fetch) and the layer.
pub(super) struct Look {
    pub(super) lod: Lod,
    pub(super) coord: Vec<Id>,
    pub(super) texels: bool,
    pub(super) layer: Option<Id>,
}

impl Tx<'_> {
    /// Word `w` of the uniform buffer, `w` a 32-bit unsigned value.
    fn ubo_word(&mut self, w: Id) -> Id {
        let u = u32_type();
        let two = self.m.constant_u32(2);
        let three = self.m.constant_u32(3);
        let zero = self.m.constant_u32(0);
        let element = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[w, two]);
        let component = self.m.emit(op::BITWISE_AND, &u, &[w, three]);
        let ptr_t = Type::Pointer(num::SC_UNIFORM, Box::new(u.clone()));
        let ptr = self.m.emit(
            op::ACCESS_CHAIN,
            &ptr_t,
            &[self.ubo, zero, element, component],
        );
        self.m.emit(op::LOAD, &u, &[ptr])
    }

    fn umin(&mut self, a: Id, b: Id) -> Id {
        let gt = self.m.emit(op::U_GREATER_THAN, &Type::Bool, &[a, b]);
        self.m.emit(op::SELECT, &u32_type(), &[gt, b, a])
    }

    /// The low (or high) half of `w`, at least 1.
    fn half_field(&mut self, w: Id, high: bool) -> Id {
        let u = u32_type();
        let v = if high {
            let sixteen = self.m.constant_u32(16);
            self.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[w, sixteen])
        } else {
            let mask = self.m.constant_u32(0xffff);
            self.m.emit(op::BITWISE_AND, &u, &[w, mask])
        };
        let zero = self.m.constant_u32(0);
        let one = self.m.constant_u32(1);
        let is0 = self.m.emit(op::I_EQUAL, &Type::Bool, &[v, zero]);
        self.m.emit(op::SELECT, &u, &[is0, one, v])
    }

    /// The float `f` floored and clamped to 0 to `max` (a 32-bit unsigned
    /// value), as a 32-bit unsigned value; NaN and below 0 give 0.
    fn floor_clamp(&mut self, f: Id, max: Id) -> Id {
        let fl = self.ext(num::GLSL_FLOOR, &[f]);
        let zero_f = self.m.constant_f32(0.0);
        let maxf = self.m.emit(op::CONVERT_U_TO_F, &Type::Float, &[max]);
        let ge0 = self
            .m
            .emit(op::F_ORD_GREATER_THAN_EQUAL, &Type::Bool, &[fl, zero_f]);
        let pos = self.m.emit(op::SELECT, &Type::Float, &[ge0, fl, zero_f]);
        let past = self
            .m
            .emit(op::F_ORD_GREATER_THAN, &Type::Bool, &[pos, maxf]);
        let c = self.m.emit(op::SELECT, &Type::Float, &[past, maxf, pos]);
        self.m.emit(op::CONVERT_F_TO_U, &u32_type(), &[c])
    }

    /// The residency code of the sparse form of a sample of texture slot
    /// `slot` at `look`: 0 resident, 1 not, from the slot's block of the
    /// uniform buffer.
    pub(super) fn residency_code(&mut self, slot: u32, look: Look) -> Result<Id, String> {
        let base = *self
            .residency
            .get(&slot)
            .ok_or_else(|| format!("no residency block for ts{slot}"))?;
        let u = u32_type();
        let c = |t: &mut Self, v: u32| t.m.constant_u32(v);
        let base_id = c(self, base);
        let head = self.ubo_word(base_id);
        let ff = c(self, 0xff);
        let levels = self.m.emit(op::BITWISE_AND, &u, &[head, ff]);
        let layers = self.half_field(head, true);
        let zero = c(self, 0);
        let one = c(self, 1);
        let not_sparse = self.m.emit(op::I_EQUAL, &Type::Bool, &[levels, zero]);
        // The last level of the view, below the block's.
        let lv1 = self.m.emit(op::I_SUB, &u, &[levels, one]);
        let lv1 = self.m.emit(op::SELECT, &u, &[not_sparse, zero, lv1]);
        let cap = c(self, RESIDENCY_LEVELS - 1);
        let last = self.umin(lv1, cap);
        let four = c(self, 4);
        // The words of level `l`'s header.
        let header = |t: &mut Self, l: Id, k: u32| -> Id {
            let at = t.m.emit(op::I_MUL, &u, &[l, four]);
            let k = t.m.constant_u32(base + 1 + k);
            let w = t.m.emit(op::I_ADD, &u, &[at, k]);
            t.ubo_word(w)
        };
        let level = match look.lod {
            Lod::Level(l) => self.umin(l, last),
            Lod::Float(f) => {
                let half = self.m.constant_f32(0.5);
                let f = self.m.emit(op::F_ADD, &Type::Float, &[f, half]);
                self.floor_clamp(f, last)
            }
            Lod::Grad(dx, dy, bias, min) => {
                // The level at level 0's size: half the log of the larger
                // squared length of the two gradients in texels.
                let size0 = header(self, zero, 2);
                let w0 = self.half_field(size0, false);
                let h0 = self.half_field(size0, true);
                let dims = [w0, h0];
                let mut len2 = Vec::new();
                for d in [&dx, &dy] {
                    let mut acc = self.m.constant_f32(0.0);
                    for (i, g) in d.iter().enumerate() {
                        let n = self
                            .m
                            .emit(op::CONVERT_U_TO_F, &Type::Float, &[dims[i.min(1)]]);
                        let t = self.m.emit(op::F_MUL, &Type::Float, &[*g, n]);
                        let sq = self.m.emit(op::F_MUL, &Type::Float, &[t, t]);
                        acc = self.m.emit(op::F_ADD, &Type::Float, &[acc, sq]);
                    }
                    len2.push(acc);
                }
                let gt = self
                    .m
                    .emit(op::F_ORD_GREATER_THAN, &Type::Bool, &[len2[1], len2[0]]);
                let big = self
                    .m
                    .emit(op::SELECT, &Type::Float, &[gt, len2[1], len2[0]]);
                let lg = self.ext(num::GLSL_LOG2, &[big]);
                let half = self.m.constant_f32(0.5);
                let mut lambda = self.m.emit(op::F_MUL, &Type::Float, &[lg, half]);
                if let Some(b) = bias {
                    lambda = self.m.emit(op::F_ADD, &Type::Float, &[lambda, b]);
                }
                if let Some(m) = min {
                    let lt = self.m.emit(op::F_ORD_LESS_THAN, &Type::Bool, &[lambda, m]);
                    lambda = self.m.emit(op::SELECT, &Type::Float, &[lt, m, lambda]);
                }
                let f = self.m.emit(op::F_ADD, &Type::Float, &[lambda, half]);
                self.floor_clamp(f, last)
            }
        };
        let first = header(self, level, 0);
        let tiles = header(self, level, 1);
        let tile = header(self, level, 2);
        let size = header(self, level, 3);
        let mut xy = Vec::new();
        for (i, coord) in look.coord.iter().take(2).enumerate() {
            let high = i == 1;
            let n = self.half_field(size, high);
            let max = self.m.emit(op::I_SUB, &u, &[n, one]);
            let texel = if look.texels {
                self.umin(*coord, max)
            } else {
                let nf = self.m.emit(op::CONVERT_U_TO_F, &Type::Float, &[n]);
                let f = self.m.emit(op::F_MUL, &Type::Float, &[*coord, nf]);
                self.floor_clamp(f, max)
            };
            let t = self.half_field(tile, high);
            let across = self.half_field(tiles, high);
            let q = self.m.emit(op::U_DIV, &u, &[texel, t]);
            let amax = self.m.emit(op::I_SUB, &u, &[across, one]);
            xy.push(self.umin(q, amax));
        }
        let (tx, ty) = (xy[0], *xy.get(1).unwrap_or(&zero));
        let z = match look.layer {
            Some(z) => {
                let zmax = self.m.emit(op::I_SUB, &u, &[layers, one]);
                self.umin(z, zmax)
            }
            None => zero,
        };
        let across = self.half_field(tiles, false);
        let down = self.half_field(tiles, true);
        let row = self.m.emit(op::I_MUL, &u, &[z, down]);
        let row = self.m.emit(op::I_ADD, &u, &[row, ty]);
        let i = self.m.emit(op::I_MUL, &u, &[row, across]);
        let i = self.m.emit(op::I_ADD, &u, &[i, tx]);
        let i = self.m.emit(op::I_ADD, &u, &[i, first]);
        let most = c(self, RESIDENCY_CODES - 1);
        let i = self.umin(i, most);
        let five = c(self, 5);
        let w = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[i, five]);
        let at = c(self, base + RESIDENCY_HEADER);
        let w = self.m.emit(op::I_ADD, &u, &[w, at]);
        let word = self.ubo_word(w);
        let thirty_one = c(self, 31);
        let bit = self.m.emit(op::BITWISE_AND, &u, &[i, thirty_one]);
        let code = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[word, bit]);
        let code = self.m.emit(op::BITWISE_AND, &u, &[code, one]);
        Ok(self.m.emit(op::SELECT, &u, &[not_sparse, zero, code]))
    }
}

#[cfg(test)]
#[path = "residency_tests.rs"]
mod tests;
