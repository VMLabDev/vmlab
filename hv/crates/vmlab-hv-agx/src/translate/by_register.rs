//! A sample whose texture number is in a register (G2031, card #3522).
//!
//! `smpf` and `smpi` name their texture by a state slot, or by a 16-bit
//! register that holds the number of the slot (Mesa's `agx_pack_texture`, and
//! its GL driver's arrays of textures). Shaders of macOS 27.3.1 choose the
//! number in each thread, so two threads of one quad or of one SIMD group can
//! have different ones.
//!
//! The module compares the number with each slot of the draw that holds a
//! texture of the kind the sample names (its dimension, and a depth format for
//! a comparison), and the one that matches is sampled as if the instruction
//! named it ([`Tx::sample`]). So no thread reads a texture that the draw does
//! not bind, and no index is uniform that is not. The other way, the table of
//! [`super::computed`], runs the draw two times, and here the textures are
//! known before the draw.
//!
//! - **The gradients** of an implicit level are those of the coordinate over
//!   the quad, taken before the choice, where all four threads run (GR3). They
//!   do not depend on the texture that a neighbour chose.
//! - **A null texture** reads zero in any shape, as when a slot names it.
//! - **Any other number** (no slot, an empty one, a texture of another
//!   dimension) reads zero, and the thread puts the number into the status
//!   word ([`super::DRAW_STATUS_TEXTURE`]), by which the renderer refuses the
//!   job by name.
//!
//! Refused by name: a kernel's (the renderer gives it no textures to choose
//! from), the sparse form, `rw`, a level query, a sampler in a register too,
//! and a program that fills a texture slot at a computed offset.

use super::{Class, Hoisted, Stage, Tx, needs_derivative};
use crate::isa::{Instr, Kind, Op, Operand};
use crate::program::Program;
#[cfg(test)]
use crate::spirv::num;
use crate::spirv::{Type, op};

/// The most textures that one sample chooses from (GR8), and the most
/// textures that all such samples of a program choose from together.
pub const MAX_REGISTER_TEXTURES: usize = 32;
pub const MAX_REGISTER_SAMPLES: usize = 2048;
/// The state slots that a number can name: those whose binding is below the
/// ones of the tile.
pub const MAX_REGISTER_SLOTS: u32 = super::TILE_BINDING - super::TEXTURE_BINDING;

/// The kind of the texture that a state slot of a draw holds. Its class is in
/// [`super::Bindings::textures`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoundTexture {
    pub slot: u32,
    /// Its SPIR-V `Dim`, whether it is arrayed, and whether it is
    /// multisampled.
    pub dim: u32,
    pub arrayed: bool,
    pub ms: bool,
    /// Its format can be compared as a depth.
    pub depth: bool,
}

/// Whether `ins` takes the number of its texture from a register.
pub(super) fn is_by_register(ins: &Instr) -> bool {
    matches!(ins.op, Op::Smpf | Op::Smpi)
        && ins.srcs[0].kind == Kind::None
        && ins.srcs[1].kind == Kind::Reg
}

/// Whether a sample of `program` takes the number of its texture from a
/// register.
pub fn in_register(program: &Program) -> bool {
    program
        .preamble
        .iter()
        .flatten()
        .chain(&program.main)
        .any(is_by_register)
}

/// Whether a sample of `program` takes the number of its sampler from a
/// register, so that it can sample through any slot that is bound (G2470).
pub fn sampler_in_register(program: &Program) -> bool {
    let code = program.preamble.iter().flatten().chain(&program.main);
    code.into_iter()
        .any(|i| matches!(i.op, Op::Smpf | Op::Smpi) && i.srcs[2].kind == Kind::Reg)
}

impl Tx<'_> {
    /// `smpf` and `smpi` whose texture number is in a register.
    pub(super) fn sample_by_register(&mut self, ins: &Instr) -> Result<(), String> {
        let texture = ins.srcs[1];
        if self.bindings.bound_textures.is_empty() {
            return Err("a texture in a register".into());
        }
        if texture.size != 16 {
            return Err("a texture number in a 32-bit register".into());
        }
        for flag in ["query_lod", "sparse", "rw", "coherent", "kill"] {
            if ins.modifier(flag) != Some(0) {
                return Err(format!("a texture in a register with {flag}"));
            }
        }
        if ins.srcs[2].kind == Kind::Reg && ins.op == Op::Smpf {
            return Err("a texture and a sampler in registers".into());
        }
        if self
            .found
            .computed_slots
            .keys()
            .any(|(sampler, _)| !sampler)
        {
            return Err("a texture in a register, and a slot filled at a computed offset".into());
        }
        let s = super::sample::shape(ins.modifier("dim").unwrap_or(0))?;
        let shadow = ins.modifier("shadow") == Some(1);
        let null = &self.bindings.null_textures;
        let slots: Vec<(u32, bool)> = self
            .bindings
            .bound_textures
            .iter()
            .filter(|t| t.slot < MAX_REGISTER_SLOTS)
            .map(|t| (t, null.contains(&t.slot)))
            .filter(|(t, null)| {
                *null
                    || (t.dim, t.arrayed, t.ms) == (s.dim, s.arrayed, s.ms) && (t.depth || !shadow)
            })
            .map(|(t, null)| (t.slot, null))
            .collect();
        self.chosen_from += slots.len();
        if slots.len() > MAX_REGISTER_TEXTURES || self.chosen_from > MAX_REGISTER_SAMPLES {
            return Err(format!(
                "a texture in a register, out of {} textures, and {} in the program so far: more than {MAX_REGISTER_TEXTURES} or {MAX_REGISTER_SAMPLES} (GR8)",
                slots.len(),
                self.chosen_from
            ));
        }
        let number = self.read(&texture, 0, false).ok_or("texture number")?;
        let grads = match self.hoisted.take() {
            Some(Hoisted::Grad(dx, dy)) => Some((dx, dy)),
            Some(_) => return Err("a value of the quad for a sample".into()),
            None if self.stage == Stage::Fragment && needs_derivative(ins) => {
                Some(self.coordinate_gradients(ins)?)
            }
            None => None,
        };
        let b = Type::Bool;
        let mut hit = self.m.constant_bool(false);
        // Each choice starts from what was known before the sample.
        let known = self.known.clone();
        for (slot, null) in slots {
            let want = self.m.constant_u32(slot);
            let here = self.m.emit(op::I_EQUAL, &b, &[number, want]);
            hit = self.m.emit(op::LOGICAL_OR, &b, &[hit, here]);
            let then = self.m.id();
            let merge = self.m.id();
            self.m.emit_void(op::SELECTION_MERGE, &[merge, 0]);
            self.m
                .emit_void(op::BRANCH_CONDITIONAL, &[here, then, merge]);
            self.m.label(then);
            self.known.clone_from(&known);
            if null {
                self.zero_dest(ins)?;
            } else {
                let mut one = ins.clone();
                one.srcs[1] = Operand {
                    kind: Kind::Ts,
                    value: i64::from(slot),
                    ..texture
                };
                self.hoisted = grads.clone().map(|(dx, dy)| Hoisted::Grad(dx, dy));
                self.sample(&one)
                    .map_err(|why| format!("a texture in a register, ts{slot}: {why}"))?;
                self.hoisted = None;
            }
            self.m.emit_void(op::BRANCH, &[merge]);
            self.m.label(merge);
        }
        let missed = self.m.emit(op::LOGICAL_NOT, &b, &[hit]);
        let then = self.m.id();
        let merge = self.m.id();
        self.m.emit_void(op::SELECTION_MERGE, &[merge, 0]);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[missed, then, merge]);
        self.m.label(then);
        self.zero_dest(ins)?;
        if self.texture_check {
            self.set_texture_status(number);
        }
        self.m.emit_void(op::BRANCH, &[merge]);
        self.m.label(merge);
        Ok(())
    }

    /// Zero in the components that a sample writes.
    fn zero_dest(&mut self, ins: &Instr) -> Result<(), String> {
        let zero = self.zero_texel(Class::Uint);
        self.put_texel(
            &ins.dests[0],
            ins.modifier("mask").unwrap_or(0),
            Class::Uint,
            zero,
        )
    }
}

#[cfg(test)]
#[path = "by_register_tests.rs"]
mod tests;
