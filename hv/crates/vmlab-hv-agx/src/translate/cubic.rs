//! The bicubic filter (G2398, card #3580), mark TR.
//!
//! A sampler whose two filters are `Bicubic` takes 4 by 4 texels, and the
//! hosts have no such filter, so the module takes the 16 texels itself. The
//! weights are those of Catmull and Rom, of a place between two texels in
//! steps of 1/256, and a normalised format keeps its range. Two public
//! texts measured that on an Apple GPU, and this is written from what they
//! say, not from their code: `geerlingguy/windfall`, pull request 174 (an M3
//! Max), and `Scion-Project/scion-kernel`, pull request 1142. The pictures
//! that a Mac with an M1 drew of our own scenes (`hv/scripts/macos-m1-gpu`,
//! card #3640) have the same weights, and say more (G2555, G2563): the packed
//! floats have no limit, the extended range formats keep their range, and a
//! texture of 32-bit floats is not filtered: the sample is the one texel at its
//! place.
//!
//! Each texel is sampled at its centre, at level 0, through a sampler of
//! nearest filters with the wrap of the bicubic one. The renderer names the
//! samplers and the textures that it holds for that ([`super::Cubic`]):
//! 2D textures, with no mip filter. Every other sample through a bicubic
//! sampler is refused by name.

use super::alu::u64_type;
use super::sample::Shape;
use super::{Class, Stage, Tx, class_type, vec4};
use crate::isa::{Instr, Kind, Operand};
use crate::spirv::{Id, Type, num, op, u32_type};

/// The range of the values of a texture that a bicubic sample keeps to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Range {
    /// 0 to 1.
    Unorm,
    /// -1 to 1.
    Snorm,
    /// Floats: the sum stays as it is.
    Any,
    /// The extended range formats (G2563, card #3640): the numbers of their 10
    /// bits, and 0 to 1 for alpha.
    Extended,
    /// Floats of 32 bits (G2555, card #3640): one texel, with no filter.
    Texel,
}

/// The smallest and the largest number of the 10 bits of an extended range
/// format.
const EXTENDED: (f32, f32) = (-384.0 / 510.0, 639.0 / 510.0);

impl Range {
    /// The word of a texture of this range in front of the keys of a draw's
    /// table: that of element `i` is `i + 1` words of 64 bits before the first
    /// key (card #3638).
    pub fn word(self) -> u64 {
        match self {
            Range::Unorm => 0,
            Range::Snorm => 1,
            Range::Any => 2,
            Range::Extended => 3,
            Range::Texel => 4,
        }
    }
}

/// The words of the buffer of a draw's table, and the bytes of it before the
/// first key: `keys` with their padding, and before them, for a module with a
/// bicubic sample, `ranges`, the [`Range::word`] of each texture. An entry of
/// the padding has a range too: the guest can make a key of all ones, which
/// finds such an entry, and the module loads the word of the entry that it
/// found (review of card #3638).
pub fn table_words(ranges: &[u64], keys: &[u64]) -> (Vec<u64>, u64) {
    let before = match ranges.len() {
        0 => 0,
        n => n.max(keys.len()),
    };
    let mut words = vec![Range::Unorm.word(); before - ranges.len()];
    words.extend(ranges.iter().rev());
    words.extend(keys);
    (words, 8 * before as u64)
}

/// The range that a sum keeps to: one that the module knows, or the
/// [`Range::word`] of the texture that the thread took from the table.
#[derive(Clone, Copy)]
pub(super) enum Clamp {
    Of(Range),
    Word(Id),
}

impl Tx<'_> {
    /// Whether state slot `ss` is of a bicubic sampler.
    pub(super) fn is_cubic(&self, ss: &Operand) -> bool {
        ss.kind == Kind::Ss && self.bindings.cubic.samplers.contains(&(ss.value as u32))
    }

    /// The sample `ins` of texture `slot` through a bicubic sampler.
    pub(super) fn sample_cubic(&mut self, ins: &Instr, slot: u32, s: Shape) -> Result<(), String> {
        let (sampler, coord, zs) = (&ins.srcs[2], &ins.srcs[3], &ins.srcs[5]);
        // The gradients that the quad gave ahead of a selection: the sampler
        // has one level.
        self.hoisted.take();
        let set = |flag: &str| ins.modifier(flag).unwrap_or(0) != 0;
        let why = if !s.plain_2d() {
            "of a view that is not one 2D image"
        } else if set("shadow") || set("gather") || set("sparse") || zs.kind != Kind::None {
            "with a comparison, a gather, an offset or a residency code"
        } else if coord.kind != Kind::Reg || coord.size != 32 {
            "at coordinates that are not 32-bit registers"
        } else {
            ""
        };
        if !why.is_empty() {
            return Err(format!("a bicubic sample {why} (G2398)"));
        }
        let range = self.cubic_range(slot)?;
        let class = Class::Float;
        let image_t = Type::Image {
            sampled_type: Box::new(class_type(class)),
            dim: s.dim,
            depth: false,
            arrayed: false,
            ms: false,
            storage: false,
        };
        let var = self.texture(slot, image_t.clone(), class, s)?;
        let image = self.m.emit(op::LOAD, &image_t, &[var]);
        let var = self.sampler(sampler.value as u32, s, false, class, false)?;
        let smp = self.m.emit(op::LOAD, &Type::Sampler, &[var]);
        let si_t = Type::SampledImage(Box::new(image_t));
        let si = self.m.emit(op::SAMPLED_IMAGE, &si_t, &[image, smp]);
        let texel = self.cubic_texel(image, si, coord, Clamp::Of(range))?;
        self.put_texel(
            &ins.dests[0],
            ins.modifier("mask").unwrap_or(0),
            class,
            texel,
        )
    }

    /// The range of the values of texture `slot` of a bicubic sample.
    pub(super) fn cubic_range(&self, slot: u32) -> Result<Range, String> {
        let textures = &self.bindings.cubic.textures;
        let range = textures.iter().find(|(ts, _)| *ts == slot).map(|(_, r)| *r);
        range.ok_or_else(|| {
            format!("a bicubic sample of ts{slot}, which is not a 2D texture of floats or normalised values (G2398)")
        })
    }

    /// The range of the texture that the computed sample here takes from
    /// element `index` of the draw's table (G2470, card #3638). The draw gives
    /// it, so the module is the same for tables of other textures. No kernel
    /// with such a sample was seen.
    pub(super) fn cubic_table_clamp(&mut self, index: Id) -> Result<Clamp, String> {
        if self.stage == Stage::Kernel {
            return Err(
                "a bicubic sample of a texture at a computed offset in a kernel (G2470)".into(),
            );
        }
        let tag = self.sample_tag()?;
        if !self.iface.cubic_tags.contains(&tag) {
            self.iface.cubic_tags.push(tag);
        }
        let wide = u64_type();
        let keys = self.computed_word(false);
        let (one, eight) = (self.m.constant_u32(1), self.m.constant_u32(8));
        let back = self.m.emit(op::I_ADD, &u32_type(), &[index, one]);
        let back = self.m.emit(op::I_MUL, &u32_type(), &[back, eight]);
        let back = self.m.emit(op::U_CONVERT, &wide, &[back]);
        let at = self.m.emit(op::I_SUB, &wide, &[keys, back]);
        Ok(Clamp::Word(self.device_load(at, &u32_type(), 4)))
    }

    /// The texel of a sample whose sampler is element `index` of the array of
    /// the bound ones: `texel`, or the bicubic one where that element is
    /// bicubic (G2470, card #3597). `clamp` is the range of the texture's values.
    pub(super) fn cubic_or(
        &mut self,
        clamp: Clamp,
        index: Id,
        [image, si]: [Id; 2],
        coord: &Operand,
        texel: Id,
    ) -> Result<Id, String> {
        let bound = self.bindings.cubic.bound.clone();
        let mut cubic: Option<Id> = None;
        for ss in &bound {
            let ss = self.m.constant_u32(*ss);
            let this = self.m.emit(op::I_EQUAL, &Type::Bool, &[index, ss]);
            cubic = Some(match cubic {
                Some(any) => self.m.emit(op::LOGICAL_OR, &Type::Bool, &[any, this]),
                None => this,
            });
        }
        let Some(cubic) = cubic else {
            return Ok(texel);
        };
        self.iface.heap_cubic = bound;
        let own = self.cubic_texel(image, si, coord, clamp)?;
        let b4 = Type::Vector(Box::new(Type::Bool), 4);
        let cubic = self.m.emit(op::COMPOSITE_CONSTRUCT, &b4, &[cubic; 4]);
        Ok(self
            .m
            .emit(op::SELECT, &vec4(Class::Float), &[cubic, own, texel]))
    }

    /// The weighted sum of the 4 by 4 texels of `image` around `coord`, each
    /// taken at its centre through `si`.
    fn cubic_texel(
        &mut self,
        image: Id,
        si: Id,
        coord: &Operand,
        clamp: Clamp,
    ) -> Result<Id, String> {
        if matches!(clamp, Clamp::Of(Range::Texel)) {
            return self.own_texel(image, si, coord);
        }
        let (f, class) = (Type::Float, Class::Float);
        self.m.capability(num::CAP_IMAGE_QUERY);
        let zero = self.m.constant_u32(0);
        let pair = Type::Vector(Box::new(u32_type()), 2);
        let size = self.m.emit(op::IMAGE_QUERY_SIZE_LOD, &pair, &[image, zero]);
        // Of each axis: the four coordinates and their weights.
        let mut axes = Vec::new();
        for i in 0..2u16 {
            let (u, n) = self.cubic_place(size, coord, i)?;
            axes.push(self.cubic_axis(u, n));
        }
        let mut sum: Option<[Id; 4]> = None;
        for &(v, wy) in &axes[1] {
            for &(u, wx) in &axes[0] {
                let weight = self.m.emit(op::F_MUL, &f, &[wx, wy]);
                let at = Type::Vector(Box::new(Type::Float), 2);
                let uv = self.m.emit(op::COMPOSITE_CONSTRUCT, &at, &[u, v]);
                let level = self.m.constant_f32(0.0);
                let words = [si, uv, num::IMAGE_OPERANDS_LOD, level];
                let texel = self
                    .m
                    .emit(op::IMAGE_SAMPLE_EXPLICIT_LOD, &vec4(class), &words);
                let part = [0u32, 1, 2, 3].map(|c| {
                    let c = self.m.emit(op::COMPOSITE_EXTRACT, &f, &[texel, c]);
                    self.m.emit(op::F_MUL, &f, &[c, weight])
                });
                sum = Some(match sum {
                    None => part,
                    Some(sum) => {
                        [0, 1, 2, 3].map(|c: usize| self.m.emit(op::F_ADD, &f, &[sum[c], part[c]]))
                    }
                });
            }
        }
        let sum = sum.ok_or("no texels")?;
        let zero_f = self.m.constant_f32(0.0);
        let one = self.m.constant_f32(1.0);
        // A limit of the colour and of alpha, for each range that has one.
        let mut kept = sum;
        for range in [Range::Unorm, Range::Snorm, Range::Extended] {
            let is = match clamp {
                Clamp::Of(of) if of == range => None,
                Clamp::Of(_) => continue,
                Clamp::Word(word) => Some(self.is_range(word, range)),
            };
            let (low, high) = match range {
                Range::Snorm => (self.m.constant_f32(-1.0), one),
                Range::Extended => (
                    self.m.constant_f32(EXTENDED.0),
                    self.m.constant_f32(EXTENDED.1),
                ),
                _ => (zero_f, one),
            };
            for (c, kept) in kept.iter_mut().enumerate() {
                let (low, high) = match (range, c) {
                    (Range::Extended, 3) => (zero_f, one),
                    _ => (low, high),
                };
                let within = self.ext(num::GLSL_FCLAMP, &[sum[c], low, high]);
                *kept = match is {
                    None => within,
                    Some(is) => self.m.emit(op::SELECT, &f, &[is, within, *kept]),
                };
            }
        }
        let filtered = self
            .m
            .emit(op::COMPOSITE_CONSTRUCT, &vec4(class), &kept);
        let Clamp::Word(word) = clamp else {
            return Ok(filtered);
        };
        let own = self.own_texel(image, si, coord)?;
        let is = self.is_range(word, Range::Texel);
        let b4 = Type::Vector(Box::new(Type::Bool), 4);
        let is = self.m.emit(op::COMPOSITE_CONSTRUCT, &b4, &[is; 4]);
        Ok(self
            .m
            .emit(op::SELECT, &vec4(class), &[is, own, filtered]))
    }

    fn is_range(&mut self, word: Id, range: Range) -> Id {
        let of = self.m.constant_u32(range.word() as u32);
        self.m.emit(op::I_EQUAL, &Type::Bool, &[word, of])
    }

    /// The coordinate `i` of `coord` and the size of its axis, as floats.
    fn cubic_place(&mut self, size: Id, coord: &Operand, i: u16) -> Result<(Id, Id), String> {
        let f = Type::Float;
        let n = self
            .m
            .emit(op::COMPOSITE_EXTRACT, &u32_type(), &[size, i.into()]);
        let n = self.m.emit(op::CONVERT_U_TO_F, &f, &[n]);
        let u = self.read(coord, i, false).ok_or("coordinate")?;
        Ok((self.m.emit(op::BITCAST, &f, &[u]), n))
    }

    /// The texel of `image` that `coord` is in, taken at its centre through
    /// `si` ([`Range::Texel`]).
    fn own_texel(&mut self, image: Id, si: Id, coord: &Operand) -> Result<Id, String> {
        let f = Type::Float;
        self.m.capability(num::CAP_IMAGE_QUERY);
        let zero = self.m.constant_u32(0);
        let pair = Type::Vector(Box::new(u32_type()), 2);
        let size = self.m.emit(op::IMAGE_QUERY_SIZE_LOD, &pair, &[image, zero]);
        let half = self.m.constant_f32(0.5);
        let mut uv = [zero; 2];
        for (i, uv) in uv.iter_mut().enumerate() {
            let (u, n) = self.cubic_place(size, coord, i as u16)?;
            let place = self.exact(op::F_MUL, &[u, n]);
            let texel = self.ext(num::GLSL_FLOOR, &[place]);
            let centre = self.exact(op::F_ADD, &[texel, half]);
            *uv = self.exact(op::F_DIV, &[centre, n]);
        }
        let at = Type::Vector(Box::new(f), 2);
        let uv = self.m.emit(op::COMPOSITE_CONSTRUCT, &at, &uv);
        let level = self.m.constant_f32(0.0);
        let words = [si, uv, num::IMAGE_OPERANDS_LOD, level];
        Ok(self
            .m
            .emit(op::IMAGE_SAMPLE_EXPLICIT_LOD, &vec4(Class::Float), &words))
    }

    /// The centres of the four texels around the coordinate `u` of an axis of
    /// `n` texels, as coordinates, each with its weight.
    fn cubic_axis(&mut self, u: Id, n: Id) -> [(Id, Id); 4] {
        let k = |t: &mut Self, v: f32| t.m.constant_f32(v);
        let (half, step, steps) = (k(self, 0.5), k(self, 1.0 / 256.0), k(self, 256.0));
        let place = self.exact(op::F_MUL, &[u, n]);
        let place = self.exact(op::F_SUB, &[place, half]);
        let texel = self.ext(num::GLSL_FLOOR, &[place]);
        // The way from that texel to the next one, to the nearest 1/256.
        let t = self.exact(op::F_SUB, &[place, texel]);
        let t = self.exact(op::F_MUL, &[t, steps]);
        let t = self.exact(op::F_ADD, &[t, half]);
        let t = self.ext(num::GLSL_FLOOR, &[t]);
        let t = self.exact(op::F_MUL, &[t, step]);
        // The factors of 1, t, t^2 and t^3 of each weight.
        [
            (-1.0, [0.0, -0.5, 1.0, -0.5]),
            (0.0, [1.0, 0.0, -2.5, 1.5]),
            (1.0, [0.0, 0.5, 2.0, -1.5]),
            (2.0, [0.0, 0.0, -0.5, 0.5]),
        ]
        .map(|(step, [a, b, c, d])| {
            let centre = k(self, step + 0.5);
            let at = self.exact(op::F_ADD, &[texel, centre]);
            let at = self.exact(op::F_DIV, &[at, n]);
            let mut weight = k(self, d);
            for factor in [c, b, a] {
                let factor = k(self, factor);
                weight = self.exact(op::F_MUL, &[weight, t]);
                weight = self.exact(op::F_ADD, &[weight, factor]);
            }
            (at, weight)
        })
    }
}
