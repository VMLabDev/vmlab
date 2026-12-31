//! The data that the general shader (`general/general.frag`, card #3736) runs.
//! The modules of the general shader are made when vmlab-hv is built and run any
//! long fragment program of the forms in [`forms`], so that a program which the
//! guest draws with for the first time waits for no build of the host's compiler.
//!
//! Each instruction of the program becomes one record of [`WORDS`] words: the
//! program is data for the host, never a constant of a module. [`lower`] makes the
//! records and says the interface that the program has, without a translation of
//! it, which takes the job 125 to 200 ms for the longest ones. An instruction, or
//! a form of one, that the general shader does not run is refused by name, and the
//! program then keeps its translated module.
//!
//! Card #3851: a long vertex program runs so too, in a vertex module of its own
//! ([`General::vertex`]). And a preamble of whole numbers and loads
//! alone gives every thread the same uniforms, so the host runs its records one time
//! for a draw ([`run_preamble`]) and the threads begin with the main part.

use super::*;
use crate::calls;
use crate::exec::f32_to_f16;
use crate::isa::{FCOND, FORMAT, ICOND, LOD_TYPE, ROUND, minifloat};

#[path = "general/ahead.rs"]
mod ahead;
#[path = "general/forms.rs"]
pub mod forms;
use forms::{FORMS, HEAD, WORDS};

/// The most instructions of a thread, beside the bound of a draw's steps, which
/// counts loops alone.
const MOST_INSTRUCTIONS: u32 = 1 << 17;
/// The halves of the thread's stack, the functions called through a register and
/// the uniform halves that the general shader has room for.
const STACK_HALVES: u32 = 128;
const CALLED: usize = 32;
const UNIFORM_HALVES: u32 = 512;

/// What the general shader runs for one draw.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct General {
    /// The words of the uniform buffer ahead of the uniforms.
    pub head: [u32; HEAD],
    pub records: Vec<u32>,
    /// The records that the host runs for each draw before it ([`run_preamble`]),
    /// none when the threads run the whole preamble.
    pub preamble: Vec<u32>,
    /// It is a vertex program, which has a module of its own and no form.
    pub vertex: bool,
    /// Which of [`FORMS`] runs it.
    pub form: usize,
    /// How to bind it: of a module of that form, with what the program takes of
    /// the draw.
    pub interface: Interface,
    /// The instructions of the main part, and the backward jumps of the program: a
    /// measurement names a program by them.
    pub instructions: usize,
    pub loops: usize,
}

/// The element of the array of samplers behind those of the heap and the bound
/// slots that a register names, in the order of [`Interface::samplers`].
fn own_samplers(i: &Interface) -> u32 {
    i.heap_samplers + i.heap_slots
}

fn operand(o: &Operand, private: &dyn Fn(u16) -> bool) -> Result<u32, String> {
    let (value, kind) = match o.kind {
        Kind::Imm => (o.value as u32, 0),
        // Every small float is a half, exactly.
        Kind::Fimm => (u32::from(f32_to_f16(minifloat(o.value as u8))), 0),
        Kind::Reg => (o.value as u32, 1),
        Kind::Uniform if o.halves().any(private) => (o.value as u32, 3),
        Kind::Uniform => (o.value as u32, 2),
        k => return Err(format!("an operand of the kind {k:?}")),
    };
    if value > 0xffff {
        return Err("an immediate of more than 16 bits".into());
    }
    if kind != 0 && o.size > 16 && value & 1 != 0 {
        return Err("a 32-bit operand at an odd half".into());
    }
    if o.kind == Kind::Reg && o.halves().any(|h| h >= 128) {
        return Err("a register past r63".into());
    }
    let size = match o.size {
        16 => 0,
        32 => 1,
        _ => 2,
    };
    let size = if matches!(o.kind, Kind::Fimm) {
        0
    } else {
        size
    };
    Ok(value
        | kind << 16
        | size << 18
        | u32::from(o.abs) << 20
        | u32::from(o.neg) << 21
        | u32::from(o.sat) << 22
        | u32::from(o.sx) << 23)
}

/// The image type of every element of the table.
const IMAGE: Image = Image {
    slot: MEMORY_SLOT,
    binding: TABLE_BINDING,
    class: Class::Float,
    ms: false,
    dim: num::DIM_2D,
    arrayed: false,
    depth: false,
};

/// The input attachment of render target `rt`.
fn attachment(rt: u32, class: Class) -> Image {
    Image {
        slot: rt,
        binding: INPUT_ATTACHMENT_BINDING + rt,
        class,
        ms: false,
        dim: num::DIM_SUBPASS_DATA,
        arrayed: false,
        depth: false,
    }
}

/// The operations of `general.frag`, in its numbers.
mod o {
    pub const FADD: u32 = 0;
    pub const FMUL: u32 = 1;
    pub const FMA: u32 = 2;
    pub const HFMA: u32 = 3;
    pub const QUOT: u32 = 4;
    pub const POW: u32 = 5;
    pub const RCP: u32 = 8;
    pub const RSQRT: u32 = 9;
    pub const RSQRTS: u32 = 10;
    pub const EXP2: u32 = 11;
    pub const LOG2: u32 = 12;
    pub const FLOOR: u32 = 13;
    pub const TRUNC: u32 = 14;
    pub const DFD: u32 = 15;
    pub const FCSEL: u32 = 16;
    pub const ICSEL: u32 = 17;
    pub const MOV: u32 = 18;
    pub const LDIMM: u32 = 19;
    pub const BITOP: u32 = 20;
    pub const SR: u32 = 21;
    pub const LDWORD: u32 = 22;
    pub const COPY: u32 = 23;
    pub const FLOW: u32 = 24;
    pub const JNONE: u32 = 25;
    pub const JANY: u32 = 26;
    pub const POP: u32 = 27;
    pub const STOP: u32 = 28;
    pub const END: u32 = 29;
    pub const CALL: u32 = 30;
    pub const NOCALL: u32 = 31;
    pub const I32: u32 = 32;
    pub const I64: u32 = 33;
    pub const TOFLOAT: u32 = 34;
    pub const TOINT: u32 = 35;
    pub const BFEIL: u32 = 36;
    pub const EXTR: u32 = 37;
    pub const SHL: u32 = 38;
    pub const ASR: u32 = 39;
    pub const LOAD: u32 = 40;
    pub const SMPF: u32 = 41;
    pub const ITER: u32 = 42;
    pub const LDTILE: u32 = 43;
    pub const STTILE: u32 = 44;
    pub const STLOAD: u32 = 45;
    pub const STSTORE: u32 = 46;
    pub const KEY: u32 = 47;
    pub const MEMBAR: u32 = 48;
    pub const STVAR: u32 = 49;
}

const RAW: u32 = 1 << 24;
const FLOAT: u32 = 1 << 25;
const KEEP_SMALL: u32 = 1 << 26;
const SAT: u32 = 1 << 8;

fn condition(ins: &Instr, name: &str, float: bool) -> Result<(u32, bool), String> {
    let code = ins.modifier(name).unwrap_or(0);
    let name = enum_name(if float { FCOND } else { ICOND }, code).ok_or("a condition")?;
    // 0 equal, 1 less, 2 greater, 3 less or a NaN, 4 greater or a NaN,
    // 5 greater or equal, 6 less or equal, 8 for the negation. As integers
    // bit 8 of 16 is for signed ones.
    Ok(match name {
        "ieq" | "feq" => (0, false),
        "seq" => (0, true),
        "ult" | "flt" => (1, false),
        "slt" => (1, true),
        "ugt" | "fgt" => (2, false),
        "sgt" => (2, true),
        "fltn" => (3, false),
        "fgtn" => (4, false),
        "fgte" => (5, false),
        "flte" => (6, false),
        "ine" | "fneq" => (8, false),
        "nseq" => (8, true),
        "ugte" | "fnlt" => (9, false),
        "sgte" => (9, true),
        "ulte" | "fngt" => (10, false),
        "slte" => (10, true),
        "fnltn" => (11, false),
        "fngtn" => (12, false),
        "fngte" => (13, false),
        "fnlte" => (14, false),
        other => return Err(format!("the condition {other}")),
    })
}

struct Lower<'a> {
    bindings: &'a Bindings,
    vertex: bool,
    /// What the instructions so far need.
    iface: Interface,
    found: bindless::Found,
    first_places: HashMap<usize, usize>,
    load_offsets: Vec<usize>,
    written: std::collections::HashSet<u16>,
    called: Vec<u32>,
}

impl Lower<'_> {
    fn op(&self, x: &Operand) -> Result<u32, String> {
        operand(x, &|h| self.written.contains(&h))
    }

    fn unset(ins: &Instr, names: &[&str]) -> Result<(), String> {
        for n in names {
            if ins.modifier(n).unwrap_or(0) != 0 {
                return Err(format!("the modifier {n}"));
            }
        }
        Ok(())
    }

    /// The varying of coefficient register `cf`, and one more than its plane.
    fn place(&mut self, cf: u32) -> Result<(u32, u32), String> {
        let b = *self
            .bindings
            .varyings
            .iter()
            .find(|b| cf >= b.cf_base && cf < b.cf_base + b.count)
            .ok_or("a coefficient register with no binding")?;
        if [SLOT_POS, SLOT_POINT_COORD, SLOT_PRIMITIVE_ID].contains(&b.slot)
            || !b.smooth
            || b.perspective
        {
            return Err("a varying that is not a smooth linear one of the vertex shader".into());
        }
        let index = b.slot + b.offset + cf - b.cf_base;
        // As `frag.rs`: what no vertex shader wrote reads 0.
        let used = self.bindings.uvs_outputs + self.bindings.uvs_halves.map_or(0, |h| h.count());
        if self.bindings.uvs_outputs != 0 && index >= used {
            return Ok((forms::INPUTS, 0));
        }
        let at = self
            .bindings
            .word_place(index)
            .unwrap_or_else(|| uvs_place(index));
        let input = 4 * at.0 + at.1;
        if input >= forms::INPUTS {
            return Err(format!("a varying at the location {}", at.0));
        }
        if !self
            .iface
            .inputs
            .iter()
            .any(|x| (x.location, x.component) == at)
        {
            self.iface.inputs.push(Input {
                slot: b.slot,
                location: at.0,
                component: at.1,
                flat: false,
                noperspective: true,
            });
        }
        if self.bindings.uvs_outputs == 0 || !self.bindings.planes {
            return Ok((input, 0));
        }
        // The translator's room for planes, so that both take the same ones.
        let base = match &self.bindings.places {
            Some(places) => places.end(),
            None => used.div_ceil(4),
        };
        let planes = &mut self
            .iface
            .planes
            .as_mut()
            .ok_or("a draw without planes")?
            .of;
        let plane = match planes.iter().position(|p| *p == at) {
            Some(n) => n as u32 + 1,
            None if planes::is_full(base, planes.len()) => 0,
            None => {
                planes.push(at);
                planes.len() as u32
            }
        };
        if plane > forms::PLANES {
            return Err("more planes than the general shader has".into());
        }
        Ok((input, plane))
    }

    /// The last words of the record of the `st_var` `ins`: below 4 a component of
    /// the position, else 4 more than the place of the varying. The second word is
    /// one more than the place of the other half, for a word of two halves.
    fn varying(&mut self, ins: &Instr) -> Result<(u32, u32), String> {
        let (value, index) = (&ins.srcs[0], &ins.srcs[1]);
        let b = self.bindings;
        if value.size != 32 || index.kind != Kind::Imm {
            return Err("a 16-bit value or an index in a register".into());
        }
        let at = index.value as u32;
        if at < 4 {
            self.iface.writes_position = true;
            return Ok((at, 0));
        }
        let clip = b.uvs_clip.map_or(0..0, |(first, n)| first..first + n);
        if Some(at) == b.uvs_point_size || Some(at) == b.uvs_layer || clip.contains(&at) {
            return Err("a point size, a layer or a clip distance".into());
        }
        // What no fragment shader reads has the place after all of them.
        let mut place = |index: u32| match b.word_place(index) {
            Some((location, component)) if 4 * location + component < forms::INPUTS => {
                if !self.iface.varyings.contains(&index) {
                    self.iface.varyings.push(index);
                }
                Ok(4 * location + component)
            }
            Some((location, _)) => Err(format!("a varying at the location {location}")),
            None => Ok(forms::INPUTS),
        };
        match b.uvs_halves.and_then(|h| h.of_word(at)) {
            Some((k, count)) => {
                let first = place(b.uvs_outputs + k)?;
                let second = match count {
                    2 => place(b.uvs_outputs + k + 1)?,
                    _ => forms::INPUTS,
                };
                Ok((4 + first, 1 + second))
            }
            None => Ok((4 + place(at)?, 0)),
        }
    }

    fn target(&mut self, ins: &Instr, size: u8, store: bool) -> Result<u32, String> {
        let offset = ins.immediate("offset").unwrap_or(0) as u32;
        let (_, rt) = *self
            .bindings
            .tile
            .iter()
            .find(|(at, _)| *at == offset)
            .ok_or("a tile offset with no render target")?;
        let b = self.bindings;
        let format = enum_name(FORMAT, ins.modifier("format").unwrap_or(0));
        // A raw access of a target of floats is one of its registers' bits.
        let class = match format {
            Some("u8norm" | "rgb10a2" | "f16") => Class::Float,
            Some("i16") if b.half_targets.contains(&rt) && size == 16 => Class::Float,
            Some("i32")
                if size == 32
                    && !b.float_targets.contains(&rt)
                    && !b.sint_targets.contains(&rt) =>
            {
                Class::Uint
            }
            _ => return Err(format!("the format {format:?} at a target of {size} bits")),
        };
        if store && (b.packed_float_targets.contains(&rt) || b.packed_unorm_targets.contains(&rt)) {
            return Err("a packed target".into());
        }
        let mask = match store {
            true => ins.modifier("mask").unwrap_or(0) & 0xf,
            false => 0xf,
        };
        match self.iface.outputs.iter_mut().find(|x| x.rt == rt) {
            Some(x) if x.class != class => {
                return Err(format!("render target {rt} as two classes"));
            }
            Some(x) => x.mask |= mask,
            None => self.iface.outputs.push(Output {
                rt,
                location: rt,
                class,
                mask,
            }),
        }
        if !store && self.iface.attachments.iter().all(|a| a.slot != rt) {
            self.iface.attachments.push(attachment(rt, class));
        }
        Ok(rt)
    }

    /// The word of the samples of `ins` whose sampler is `sampler`.
    fn sampler(&mut self, sampler: &Operand) -> Result<u32, String> {
        let slot = sampler.value as u32;
        if self.bindings.computed == Computed::Probe {
            return match sampler.kind {
                Kind::Ss | Kind::Reg => Ok(0),
                _ => Err("the sampler of a sample".into()),
            };
        }
        let cubic = &self.bindings.cubic;
        match sampler.kind {
            Kind::Ss => {
                if cubic.samplers.contains(&slot) || self.found.computed_slot(true, slot) {
                    return Err("a bicubic or computed sampler".into());
                }
                let n = self.iface.samplers.iter().position(|x| x.slot == slot);
                let n = n.unwrap_or_else(|| {
                    self.iface.samplers.push(Sampler {
                        slot,
                        binding: SAMPLER_BINDING + slot,
                        plain_2d: true,
                        divided: false,
                        cubic: false,
                        class: Some(Class::Float),
                        compares: false,
                    });
                    self.iface.samplers.len() - 1
                });
                Ok(own_samplers(&self.iface) + n as u32)
            }
            Kind::Reg if self.iface.heap_samplers != 0 && sampler.size == 16 => {
                if !cubic.bound.is_empty() {
                    return Err("a bicubic sampler of a register".into());
                }
                // The bound slots have no first handle to subtract.
                Ok(slot | 1 << 8 | u32::from(self.iface.heap_bound) << 9)
            }
            _ => Err("the sampler of a sample".into()),
        }
    }

    /// The record of `ins`; none for one that does nothing here.
    fn one(
        &mut self,
        ins: &Instr,
        pre: bool,
        last: bool,
        looped: bool,
    ) -> Result<Option<[u32; WORDS]>, String> {
        let mut w = [0u32; WORDS];
        let of_fragment = matches!(
            ins.op,
            Op::Dfdx
                | Op::Dfdy
                | Op::Mfsr
                | Op::Smpf
                | Op::TexStateStore
                | Op::Iter
                | Op::LdTile
                | Op::StTile
                | Op::CallReg
        );
        if self.vertex && of_fragment {
            return Err("the general shader does not have it in a vertex program".into());
        }
        let nsrc = |n: u32| n << 28;
        let sat = if ins.modifier("sat") == Some(1) {
            SAT
        } else {
            0
        };
        // Of each source before the instruction changes what is known.
        let words: Vec<_> = ins.srcs.iter().map(|s| self.op(s)).collect();
        let src = |n: usize| words[n].clone();
        if let Some(d) = ins.dests.first()
            && matches!(d.kind, Kind::Reg | Kind::Uniform)
        {
            w[1] = self.op(d)?;
        }
        let mask = ins.modifier("mask").unwrap_or(0) << 20;
        let d16 = ins.dests.first().is_some_and(|d| d.size == 16);
        match ins.op {
            Op::Fadd | Op::Hadd | Op::Fmul | Op::Hmul => {
                Self::unset(ins, &["kill"])?;
                let code = match ins.op {
                    Op::Fadd | Op::Hadd => o::FADD,
                    _ if ins.modifier("quotient") == Some(1) && d16 => o::QUOT,
                    _ => o::FMUL,
                };
                w[0] = code | nsrc(2) | FLOAT | sat;
                (w[2], w[3]) = (src(0)?, src(1)?);
            }
            Op::Ffma | Op::Hfma => {
                let half = |x: &Operand| x.kind == Kind::Fimm || x.size == 16;
                let code = match ins.op {
                    Op::Ffma if ins.modifier("pow") == Some(1) => o::POW,
                    Op::Hfma if d16 && ins.srcs.iter().all(half) => o::HFMA,
                    Op::Hfma if ins.srcs.iter().all(half) => {
                        return Err("a half sum into 32 bits".into());
                    }
                    _ => o::FMA,
                };
                w[0] = code | nsrc(3) | FLOAT | sat;
                (w[2], w[3], w[4]) = (src(0)?, src(1)?, src(2)?);
            }
            Op::Rcp | Op::Rsqrt | Op::Rsqrts | Op::Exp2 | Op::Log2 | Op::Floor | Op::Trunc => {
                let code = match ins.op {
                    Op::Rcp => o::RCP,
                    Op::Rsqrt => o::RSQRT,
                    Op::Rsqrts => o::RSQRTS,
                    Op::Exp2 => o::EXP2,
                    Op::Log2 => o::LOG2,
                    Op::Floor => o::FLOOR,
                    _ => o::TRUNC,
                };
                w[0] = code | nsrc(1) | FLOAT | sat;
                w[2] = src(0)?;
            }
            Op::Dfdx | Op::Dfdy => {
                Self::unset(ins, &["kill"])?;
                w[0] = o::DFD | nsrc(1) | FLOAT | KEEP_SMALL | sat;
                w[2] = src(0)?;
                w[6] = u32::from(ins.op == Op::Dfdy);
            }
            Op::Fcsel | Op::Icsel => {
                let float = ins.op == Op::Fcsel;
                let (c, signed) = condition(ins, "condition", float)?;
                w[0] = if float { o::FCSEL } else { o::ICSEL } | nsrc(4) | RAW | c << 12;
                (w[2], w[3], w[4], w[5]) = (src(0)?, src(1)?, src(2)?, src(3)?);
                if signed {
                    w[2] |= 1 << 23;
                    w[3] |= 1 << 23;
                }
            }
            Op::Mov => {
                w[0] = o::MOV | nsrc(1) | RAW;
                w[2] = src(0)?;
            }
            Op::Ldimm16 | Op::Ldimm32 => {
                if ins.is_ldimm32_with_kill() {
                    return Err("the modifier kill".into());
                }
                let n = self.load_offsets.iter().position(|at| *at == ins.offset);
                match (self.iface.load_words, n) {
                    (Some((first, _)), Some(n)) if !pre => {
                        w[0] = o::LDWORD | RAW;
                        w[6] = HEAD as u32 + first + n as u32;
                    }
                    _ => {
                        w[0] = o::LDIMM | RAW;
                        w[6] = ins.immediate("imm").unwrap_or(0) as u32;
                    }
                }
            }
            Op::And | Op::Andn1 | Op::Andn2 | Op::Or | Op::Xor => {
                w[0] = o::BITOP | nsrc(2) | RAW;
                (w[2], w[3]) = (src(0)?, src(1)?);
                w[6] = match ins.op {
                    Op::And => 0,
                    Op::Andn1 => 2, // ~a & b
                    Op::Andn2 => 1, // a & ~b
                    Op::Or => 3,
                    _ => 4,
                };
            }
            Op::Mfsr => {
                w[0] = o::SR | RAW;
                w[6] = match ins.modifier("sr") {
                    Some(80) => 0,
                    Some(81) => 1,
                    Some(62) => 2,
                    sr => {
                        let name = sr.and_then(|v| enum_name(crate::isa::SR, v));
                        return Err(format!("the special register {name:?}"));
                    }
                };
            }
            Op::UniformStore => {
                let (d, s) = (&ins.dests[0], &ins.srcs[0]);
                let n = d.halves().count();
                if n != s.halves().count() || s.kind != Kind::Reg {
                    return Err("a store of another size".into());
                }
                w[0] = o::COPY;
                w[1] = d.value as u32 | 3 << 16;
                w[2] = s.value as u32 | 1 << 16;
                w[6] = n as u32;
            }
            Op::IfIcmp
            | Op::ElseIcmp
            | Op::WhileIcmp
            | Op::IfFcmp
            | Op::ElseFcmp
            | Op::WhileFcmp => {
                let float = matches!(ins.op, Op::IfFcmp | Op::ElseFcmp | Op::WhileFcmp);
                let kind = match ins.op {
                    Op::IfIcmp | Op::IfFcmp => 0,
                    Op::ElseIcmp | Op::ElseFcmp => 1,
                    _ => 2,
                };
                let (c, signed) = condition(ins, "cond", float)?;
                w[0] = o::FLOW | c << 12 | u32::from(float) << 16 | kind << 17;
                w[6] = ins.immediate("nest").unwrap_or(0) as u32;
                w[2] = src(0)?;
                match (self.iface.call_words, ins.immediate(calls::CALLED)) {
                    (Some((first, _)), Some(n)) if !float => {
                        w[0] |= nsrc(1);
                        w[7] = HEAD as u32 + first + n as u32;
                    }
                    (None, Some(_)) => return Err("a call with no word".into()),
                    _ => {
                        w[0] |= nsrc(2);
                        w[3] = src(1)?;
                        if signed {
                            w[2] |= 1 << 23;
                            w[3] |= 1 << 23;
                        }
                    }
                }
            }
            Op::PopExec => {
                w[0] = o::POP;
                w[6] = ins.immediate("nest").unwrap_or(0) as u32;
            }
            Op::JmpNone | Op::JmpAny => {
                w[0] = if ins.op == Op::JmpNone {
                    o::JNONE
                } else {
                    o::JANY
                };
            }
            Op::Stop if last => return Ok(None),
            Op::Stop => w[0] = o::STOP,
            Op::Iadd | Op::Isub | Op::Imul | Op::Imadd | Op::Imsub => {
                Self::unset(ins, &["sat"])?;
                let wide = ins.dests[0].size == 64 || ins.srcs.iter().any(|s| s.size == 64);
                let times = matches!(ins.op, Op::Imul | Op::Imadd | Op::Imsub);
                let plus = ins.op != Op::Imul;
                let minus = matches!(ins.op, Op::Isub | Op::Imsub);
                w[0] = if wide { o::I64 } else { o::I32 }
                    | if wide { 0 } else { RAW }
                    | ins.modifier("shift").unwrap_or(0) << 16;
                w[6] = u32::from(times) | u32::from(plus) << 1 | u32::from(minus) << 2;
                w[0] |= nsrc(if wide { 0 } else { 3 });
                w[2] = src(0)?;
                if times {
                    w[3] = src(1)?;
                }
                if plus {
                    w[4] = src(ins.srcs.len() - 1)?;
                }
            }
            Op::U16ToF | Op::S16ToF | Op::U32ToF | Op::S32ToF => {
                if ins.modifier("round").unwrap_or(0) != 1
                    && (d16 || matches!(ins.op, Op::U32ToF | Op::S32ToF))
                {
                    return Err("an inexact conversion rounded toward zero".into());
                }
                w[0] = o::TOFLOAT | nsrc(1) | FLOAT | KEEP_SMALL;
                w[2] = src(0)?;
                w[6] = u32::from(matches!(ins.op, Op::S16ToF | Op::S32ToF))
                    | u32::from(matches!(ins.op, Op::U16ToF | Op::S16ToF)) << 1;
            }
            Op::FToU16 | Op::FToS16 | Op::FToU32 | Op::FToS32 => {
                if !matches!(ins.srcs[0].kind, Kind::Reg | Kind::Uniform) {
                    return Err("an immediate float".into());
                }
                let even = enum_name(ROUND, ins.modifier("round").unwrap_or(0)) == Some("rte");
                w[0] = o::TOINT | nsrc(1) | RAW;
                w[2] = src(0)? & !(7 << 20);
                w[6] = u32::from(matches!(ins.op, Op::FToS16 | Op::FToS32))
                    | u32::from(matches!(ins.op, Op::FToU16 | Op::FToS16)) << 1
                    | u32::from(even) << 2;
            }
            Op::Shr | Op::Shl | Op::Bfeil | Op::Extr => {
                let m = ins.immediate("bitmask").unwrap_or(0) as u32;
                w[7] = if m == 0 {
                    u32::MAX
                } else {
                    ((1u64 << m) - 1) as u32
                };
                w[0] = RAW | nsrc(3);
                match ins.op {
                    Op::Shr | Op::Shl => {
                        w[0] |= if ins.op == Op::Shr { o::BFEIL } else { o::SHL };
                        (w[3], w[4]) = (src(0)?, src(1)?);
                    }
                    _ => {
                        w[0] |= if ins.op == Op::Extr {
                            o::EXTR
                        } else {
                            o::BFEIL
                        };
                        (w[2], w[3], w[4]) = (src(0)?, src(1)?, src(2)?);
                    }
                }
            }
            Op::Asr => {
                let third = &ins.srcs[2];
                if third.kind != Kind::Imm
                    || third.value != 0
                    || ins.immediate("bitmask").unwrap_or(0) != 0
                    || ins.srcs[0].size == 64
                    || ins.dests[0].size == 64
                {
                    return Err("a third source, a mask or 64 bits".into());
                }
                w[0] = o::ASR | RAW | nsrc(3);
                // A 16-bit source takes its sign.
                (w[3], w[4]) = (src(0)? | 1 << 23, src(1)?);
            }
            Op::StVar if self.vertex => {
                w[0] = o::STVAR | nsrc(1);
                w[2] = src(0)?;
                (w[6], w[7]) = self.varying(ins)?;
            }
            Op::Load => {
                let (d, base, index) = (&ins.dests[0], &ins.srcs[0], &ins.srcs[1]);
                let size = match enum_name(FORMAT, ins.modifier("format").unwrap_or(0)) {
                    Some("i8") => 0,
                    Some("i16") => 1,
                    Some("i32") if d.size == 32 => 2,
                    other => return Err(format!("the format {other:?}")),
                };
                if d.kind != Kind::Reg || base.size != 64 || mask == 0 {
                    return Err("the registers of a load".into());
                }
                let shift = ins.modifier("shift").unwrap_or(0);
                w[0] = o::LOAD | mask | size << 12 | (shift + size) << 16;
                w[2] = self.op(base)?;
                match index.kind {
                    Kind::Imm => w[6] = index.value as i32 as u32,
                    Kind::Reg => {
                        w[3] = self.op(index)?;
                        w[7] = 1 + u32::from(index.sx);
                    }
                    _ => return Err("the index of a load".into()),
                }
            }
            Op::TexStateStore => {
                let slot = ins.dests[0].value as u32;
                if !pre || !self.found.computed_slot(false, slot) || slot >= 4 {
                    return Err("a state store that no sample takes its key from".into());
                }
                if ins.srcs[1].size != 32 || ins.srcs[1].sx {
                    return Err("the offset of a state store".into());
                }
                w[0] = o::KEY;
                w[1] = slot;
                let base = Operand {
                    size: 64,
                    count: 1,
                    ..ins.srcs[0]
                };
                w[2] = self.op(&base)?;
                w[3] = self.op(&ins.srcs[1])?;
            }
            Op::Smpf => {
                Self::unset(
                    ins,
                    &[
                        "shadow",
                        "sparse",
                        "kill",
                        "rw",
                        "coherent",
                        "gather",
                        "query_lod",
                    ],
                )?;
                let (heap, texture, sampler, coord, lod, zs) = (
                    &ins.srcs[0],
                    &ins.srcs[1],
                    &ins.srcs[2],
                    &ins.srcs[3],
                    &ins.srcs[4],
                    &ins.srcs[5],
                );
                let s = sample::shape(ins.modifier("dim").unwrap_or(0))?;
                if !s.plain_2d() || s.ms || zs.kind != Kind::None || pre {
                    return Err("a sample of another view than one 2D image".into());
                }
                if coord.kind != Kind::Reg
                    || coord.size != 32
                    || ins.dests[0].size != 16 && ins.dests[0].size != 32
                {
                    return Err("the coordinates of a sample".into());
                }
                match (heap.kind, texture.kind) {
                    (Kind::None, Kind::Ts)
                        if self.found.computed_slot(false, texture.value as u32) =>
                    {
                        w[4] = texture.value as u32 | 1 << 31;
                    }
                    (Kind::Uniform, Kind::Reg)
                        if let Some((base, _)) = self.found.computed.get(&(false, ins.offset)) =>
                    {
                        if texture.size != 32 {
                            return Err("a 16-bit descriptor offset".into());
                        }
                        let base = Operand {
                            value: i64::from(*base),
                            size: 64,
                            count: 1,
                            ..*heap
                        };
                        w[5] = self.op(&base)?;
                        w[4] = self.op(texture)?;
                    }
                    _ => return Err("a texture with a slot of its own".into()),
                }
                let at = self
                    .first_places
                    .get(&ins.offset)
                    .copied()
                    .unwrap_or(ins.offset);
                if at >= computed::TAG_PART_BYTES {
                    return Err("a sample past what a tag holds".into());
                }
                w[6] = (at / 2) as u32;
                let classes = &self.bindings.table_classes;
                let class = classes.iter().find(|(t, _)| *t == w[6]).map(|(_, c)| *c);
                if let Computed::Table { class: all, .. } = self.bindings.computed {
                    if class.unwrap_or(all) != Class::Float {
                        return Err("a sample of integers".into());
                    }
                    if self.iface.table_tags.iter().all(|u| u.tag != w[6]) {
                        self.iface.table_tags.push(TableTag {
                            tag: w[6],
                            image: IMAGE,
                            load: false,
                        });
                    }
                }
                w[7] = self.sampler(sampler)?;
                let slot = sampler.value as u32;
                let pixel =
                    sampler.kind == Kind::Ss && self.bindings.pixel_samplers.contains(&slot);
                let regs = matches!(lod.kind, Kind::Reg | Kind::Uniform);
                let mode = match enum_name(LOD_TYPE, ins.modifier("lod_type").unwrap_or(0)) {
                    Some("auto_lod") if lod.kind == Kind::Imm && lod.value == 0 => {
                        if pixel {
                            3
                        } else {
                            0
                        }
                    }
                    Some("auto_lod_bias") if regs => {
                        if pixel {
                            3
                        } else {
                            1
                        }
                    }
                    Some("lod_min") if regs => 2,
                    other => return Err(format!("the level {other:?}")),
                };
                if regs {
                    w[2] = self.op(&Operand {
                        size: 16,
                        count: 1,
                        ..*lod
                    })?;
                }
                w[0] = o::SMPF | mask | mode << 12;
                w[3] = self.op(coord)?;
            }
            Op::Iter => {
                Self::unset(ins, &["kill", "elide", "interpolation"])?;
                let d = &ins.dests[0];
                if ins.srcs[0].kind != Kind::Cf {
                    return Err("a coefficient register named by a register".into());
                }
                w[0] = o::ITER | sat | u32::from(d.count) << 20;
                for k in 0..u32::from(d.count) {
                    let (input, plane) = self.place(ins.srcs[0].value as u32 + k)?;
                    w[6] |= input << (8 * k);
                    w[7] |= plane << (8 * k);
                }
            }
            Op::LdTile => {
                Self::unset(ins, &["x1", "y1"])?;
                if ins.immediate("offset").unwrap_or(0) as u32 & frag::TILE_PLACE != 0 {
                    return Err("a load at a place of the tile".into());
                }
                w[0] = o::LDTILE | mask;
                w[6] = self.target(ins, ins.dests[0].size, false)?;
            }
            Op::StTile => {
                Self::unset(ins, &["y16", "explicit_coords"])?;
                let samples = &ins.srcs[2];
                if samples.kind != Kind::Imm || samples.value & 0xff != 0xff {
                    return Err("a store of some samples".into());
                }
                w[0] = o::STTILE | mask;
                w[2] = self.op(&ins.srcs[0])?;
                w[6] = self.target(ins, ins.srcs[0].size, true)?;
            }
            Op::StackLoad | Op::StackStore => {
                Self::unset(ins, &["shift"])?;
                let store = ins.op == Op::StackStore;
                let value = if store { &ins.srcs[0] } else { &ins.dests[0] };
                let index = &ins.srcs[usize::from(store)];
                let size = match enum_name(FORMAT, ins.modifier("format").unwrap_or(0)) {
                    Some("i16") => 1,
                    Some("i32") if value.size == 32 => 2,
                    other => return Err(format!("the format {other:?}")),
                };
                w[0] = if store { o::STSTORE } else { o::STLOAD } | mask | size << 12;
                w[2] = self.op(value)?;
                match index.kind {
                    Kind::Imm => w[6] = index.value as u32,
                    Kind::Reg if index.size == 32 => {
                        w[0] |= nsrc(0);
                        w[3] = self.op(index)?;
                        w[7] = 1;
                        w[6] = ins.immediate(calls::STACK_BASE).unwrap_or(0) as u32;
                    }
                    _ => return Err("the index of a stack access".into()),
                }
            }
            Op::StackAdjust => return Ok(None),
            Op::CallReg if ins.modifier(calls::MARK) == Some(calls::MARK_CALL) => {
                w[0] = o::CALL | nsrc(1);
                w[2] = src(0)?;
                w[6] = u32::from(!looped);
            }
            Op::CallReg if ins.modifier(calls::MARK) == Some(calls::MARK_NONE) => {
                w[0] = o::NOCALL | nsrc(1);
                w[2] = src(0)?;
            }
            Op::MemoryBarrier => w[0] = o::MEMBAR,
            Op::Wait
            | Op::PixWait
            | Op::PixRel
            | Op::ImageBarrier1
            | Op::ImageBarrier2
            | Op::ImageBarrier3
            | Op::ImageBarrier4
            | Op::FlushMemoryToTexture => return Ok(None),
            _ => return Err("the general shader does not have it".into()),
        }
        Ok(Some(w))
    }
}

/// The records of the program `program` of `stage`, or what of it, or of the draw,
/// the general shader does not have.
pub fn lower(program: &Program, stage: Stage, bindings: &Bindings) -> Result<General, String> {
    let vertex = stage == Stage::Vertex;
    let probe = bindings.computed == Computed::Probe;
    let (images, samplers) = match bindings.computed {
        Computed::Table {
            images, samplers, ..
        } => (images, samplers),
        _ => (0, 0),
    };
    let foreign = [
        ("more than one sample a pixel", bindings.samples > 1),
        ("a table of samplers", samplers != 0),
        ("more textures than the table", images > forms::IMAGES),
        ("an image by address", !bindings.address_images.is_empty()),
        (
            "varyings that are not of a draw",
            !vertex && !bindings.uvs_varyings,
        ),
        // The exchange of a quad decides which branches are taken.
        ("no exchange in a quad", !vertex && !bindings.quads),
    ];
    if let Some((what, _)) = foreign.iter().find(|x| x.1) {
        return Err(format!("the draw has {what}"));
    }
    let parts = [
        program.preamble.as_deref().unwrap_or(&[]),
        &program.main[..],
    ];
    let written = |parts: &[&[Instr]]| -> std::collections::HashSet<u16> {
        let instructions = parts.iter().flat_map(|p| p.iter());
        let dests = instructions.flat_map(|i| i.dests.iter());
        let uniforms = dests.filter(|x| x.kind == Kind::Uniform);
        uniforms.flat_map(|x| x.halves()).collect()
    };
    // What the host runs of the preamble, what the threads do, and the main part,
    // which finds what the host wrote in the uniform buffer.
    let ahead::Split { host, threads } = ahead::split(parts[0]).unwrap_or(ahead::Split {
        host: Vec::new(),
        threads: parts[0].to_vec(),
    });
    let parts = [&host[..], &threads[..], parts[1]];
    let found = bindless::find(program).map_err(|e| e.to_string())?;
    let calls = calls::by_register(&program.main);
    let words = OwnWords {
        called: match bindings.call_words {
            true => calls::call_words(&program.main),
            false => 0,
        },
        offsets: match bindings.call_words {
            true => calls::load_offsets(&program.main).len() as u32,
            false => 0,
        },
        placed: false,
        probe,
        images: 0,
    };
    let mut iface = words.interface(uniform_halves(program), Vec::new());
    if iface.uniform_halves > UNIFORM_HALVES {
        return Err(format!("{} uniform halves", iface.uniform_halves));
    }
    let end = HEAD as u32 + words.end(&iface);
    if end > forms::UNIFORM_WORDS {
        return Err(format!("a uniform buffer of {end} words"));
    }
    iface.computed = found.has_computed() || calls && probe;
    iface.descriptors = found.descriptors.clone();
    iface.counts_steps = bindings.count_steps && flow::has_loop(program);
    iface.checks_calls = bindings.count_steps && calls && !probe;
    iface.quad_swaps = !vertex;
    iface.sampler_per_thread = !probe && !vertex;
    // The module has the address table in its push constants, used or not.
    iface.push_bytes = PUSH_BYTES;
    iface.planes = (!vertex).then(|| Planes {
        base: forms::PLANES_BASE,
        of: Vec::new(),
    });
    let by_register = |i: &Instr| i.op == Op::Smpf && i.srcs[2].kind == Kind::Reg;
    if !probe && program.main.iter().any(by_register) {
        let (n, bound) = bindless::heap_size(bindings)?;
        iface.heap_samplers = n;
        iface.heap_bound = bound;
        iface.heap_slots = match bound {
            true => 0,
            false => bindings.bound_samplers.min(bindless::HEAP_FIRST_HANDLE),
        };
    }
    let mut l = Lower {
        bindings,
        vertex,
        iface,
        found,
        first_places: match bindings.copies_apart {
            true => HashMap::new(),
            false => shared::first_places(&program.main),
        },
        load_offsets: match bindings.call_words {
            true => calls::load_offsets(&program.main)
                .into_iter()
                .map(|x| x.0)
                .collect(),
            false => Vec::new(),
        },
        written: written(&parts[1..]),
        called: calls::call_addresses(&program.main),
    };
    let mut records: Vec<u32> = Vec::new();
    let mut preamble: Vec<u32> = Vec::new();
    let mut backward = 0;
    for (n, part) in parts.into_iter().enumerate() {
        let name = ["preamble", "preamble", "main"][n];
        let start = (records.len() / WORDS) as u32;
        let last = part.last().filter(|i| i.op == Op::Stop).map(|i| i.offset);
        let loops: Vec<(i64, i64)> = part
            .iter()
            .filter(|i| i.op == Op::JmpAny)
            .map(|i| (flow::jump_target(i), i.offset as i64))
            .collect();
        backward += loops.len();
        let looped = |at: usize| loops.iter().any(|(a, b)| (*a..=*b).contains(&(at as i64)));
        // Where the record of each instruction is: that of the next one for an
        // instruction that has none.
        let mut at = HashMap::new();
        let mut weight = Vec::new();
        let mut jumps = Vec::new();
        for i in part {
            let next = start + weight.len() as u32;
            at.insert(i.offset as i64, next);
            let r = l
                .one(i, n != 2, Some(i.offset) == last, looped(i.offset))
                .map_err(|why| format!("{name} {:#x}: {}: {why}", i.offset, i.op.name()))?;
            let Some(r) = r else { continue };
            if matches!(i.op, Op::JmpNone | Op::JmpAny) {
                jumps.push((next, i));
            }
            weight.push(match i.op {
                Op::Load | Op::Smpf => flow::MEMORY_STEPS as u32,
                _ => 1,
            });
            records.extend(r);
        }
        let end = part.last().map_or(0, |i| (i.offset + i.len()) as i64);
        at.insert(end, start + weight.len() as u32);
        for (from, i) in jumps {
            let to = *at
                .get(&flow::jump_target(i))
                .ok_or_else(|| format!("{name} {:#x}: a jump to no instruction", i.offset))?;
            let w = &mut records[from as usize * WORDS..][..WORDS];
            w[6] = to;
            if i.op == Op::JmpAny {
                // The steps of a pass of the loop.
                w[7] = weight
                    .get((to - start) as usize..=(from - start) as usize)
                    .ok_or_else(|| format!("{name} {:#x}: a jump forward", i.offset))?
                    .iter()
                    .sum();
            }
        }
        let mut end = [0; WORDS];
        end[0] = o::END;
        end[6] = u32::from(n == 2);
        records.extend(end);
        if n == 0 && !host.is_empty() {
            preamble = std::mem::take(&mut records);
        }
        if n == 0 {
            records.clear();
        }
    }
    let stack = 2 * stack::stack_words(program);
    if stack > STACK_HALVES {
        return Err(format!("a stack of {stack} halves"));
    }
    if l.called.len() > CALLED {
        return Err(format!("{} functions", l.called.len()));
    }
    // The words that the threads copy, as the program writes some of them.
    let private = (parts[1..].iter().flat_map(|p| p.iter()))
        .flat_map(|i| i.srcs.iter().chain(&i.dests))
        .filter(|o| o.kind == Kind::Uniform && o.halves().any(|h| l.written.contains(&h)))
        .flat_map(|o| o.halves().map(|h| u32::from(h) / 2));
    let copied = private.fold(None, |r: Option<(u32, u32)>, w| match r {
        None => Some((w, w + 1)),
        Some((first, end)) => Some((first.min(w), end.max(w + 1))),
    });
    let copied = copied.unwrap_or_default();
    let called = l.called;
    let mut iface = l.iface;
    if own_samplers(&iface) + iface.samplers.len() as u32 > forms::SAMPLERS {
        return Err(format!(
            "{} samplers",
            own_samplers(&iface) + iface.samplers.len() as u32
        ));
    }
    if vertex {
        iface.outputs.clear();
        if !iface.writes_position {
            return Err("no position".into());
        }
    } else if !probe {
        iface.table_images = forms::IMAGES;
        iface.table_image = Some(IMAGE);
    }
    let form = if vertex {
        0
    } else {
        form_of(&mut iface, bindings)?
    };
    let mut head = [0; HEAD];
    let after_head = |first: u32| HEAD as u32 + first;
    (head[15], head[0]) = copied;
    head[3] = stack;
    head[4] = u32::from(iface.checks_calls) << 1;
    head[5] = iface.call_words.map_or(0, |(first, _)| after_head(first));
    head[6] = called
        .iter()
        .enumerate()
        .fold(0, |m, (n, a)| m | u32::from(*a != 0) << n);
    head[7] = computed::table_entries(iface.table_images);
    head[8] = iface.table_images;
    head[9] = iface.probe_word.map_or(0, after_head);
    head[10] = MOST_INSTRUCTIONS;
    head[11] = iface.heap_samplers;
    head[12] = iface.heap_slots;
    if vertex {
        head[13] = bindings.position.w_clamp.unwrap_or(0);
        head[14] = bindings.position.screen.unwrap_or(0);
    }
    Ok(General {
        head,
        records,
        preamble,
        vertex,
        form,
        interface: iface,
        instructions: program.main.len(),
        loops: backward,
    })
}

/// What `general.frag` holds for a thread, as far as a preamble of
/// [`ahead`] gives the host needs it.
struct Thread<'a> {
    regs: [u16; 128],
    uniforms: &'a mut [u8],
}

impl Thread<'_> {
    fn half(&self, kind: u32, at: usize) -> Option<u16> {
        match kind {
            1 => self.regs.get(at).copied(),
            _ => {
                let bytes = self.uniforms.get(2 * at..2 * at + 2)?;
                Some(u16::from_le_bytes([bytes[0], bytes[1]]))
            }
        }
    }

    /// The operand `o` in as many bits as it has, with its sign when it says so.
    fn wide(&self, o: u32) -> Option<u64> {
        let (at, kind) = (o & 0xffff, o >> 16 & 3);
        if kind == 0 {
            return Some(u64::from(at));
        }
        let signed = o & 1 << 23 != 0;
        let halves = 1usize << (o >> 18 & 3);
        let mut v = 0;
        for n in 0..halves {
            v |= u64::from(self.half(kind, at as usize + n)?) << (16 * n);
        }
        Some(match (halves, signed) {
            (1, true) => v as u16 as i16 as i64 as u64,
            (2, true) => v as u32 as i32 as i64 as u64,
            _ => v,
        })
    }

    fn put(&mut self, o: u32, v: u64) -> Option<()> {
        let (at, kind) = ((o & 0xffff) as usize, o >> 16 & 3);
        for n in 0..1usize << (o >> 18 & 3) {
            let half = (v >> (16 * n)) as u16;
            match kind {
                1 => *self.regs.get_mut(at + n)? = half,
                _ => (self.uniforms.get_mut(2 * (at + n)..2 * (at + n) + 2)?)
                    .copy_from_slice(&half.to_le_bytes()),
            }
        }
        Some(())
    }
}

/// Run the records `preamble` of [`General::preamble`] as `general.frag` does,
/// on the uniform registers `uniforms`, which it changes. `word` gives the 32 bits
/// of guest memory at an address that is a multiple of four, and 0 where nothing
/// maps. `None` when a record names no register or uniform that there is.
pub fn run_preamble(
    preamble: &[u32],
    uniforms: &mut [u8],
    word: &mut dyn FnMut(u64) -> u32,
) -> Option<()> {
    let mut t = Thread {
        regs: [0; 128],
        uniforms,
    };
    for w in preamble.as_chunks::<WORDS>().0 {
        let (op, sources) = (w[0] & 0xff, (w[0] >> 28) as usize);
        let mut s = [0u32; 4];
        for (n, s) in s.iter_mut().enumerate().take(sources) {
            *s = t.wide(w[2 + n])? as u32;
        }
        let [a, b, c, d] = s;
        let condition = w[0] >> 12 & 15;
        let result = match op {
            o::MOV => a,
            o::LDIMM => w[6],
            o::ICSEL => {
                let sign = if w[2] & 1 << 23 != 0 { 1 << 31 } else { 0 };
                let (a, b) = (a ^ sign, b ^ sign);
                let holds = match condition & 7 {
                    0 => a == b,
                    1 => a < b,
                    _ => a > b,
                };
                if holds != (condition & 8 != 0) { c } else { d }
            }
            o::BITOP => match w[6] {
                0 => a & b,
                1 => a & !b,
                2 => !a & b,
                3 => a | b,
                _ => a ^ b,
            },
            o::I32 => {
                let x = if w[6] & 4 != 0 { c.wrapping_neg() } else { c };
                let first = if w[6] & 1 != 0 { a.wrapping_mul(b) } else { a };
                first.wrapping_add(x << (w[0] >> 16 & 7))
            }
            o::I64 => {
                let mut v = t.wide(w[2])?;
                if w[6] & 1 != 0 {
                    v = v.wrapping_mul(t.wide(w[3])?);
                }
                if w[6] & 2 != 0 {
                    let x = t.wide(w[4])?;
                    let x = if w[6] & 4 != 0 { x.wrapping_neg() } else { x };
                    v = v.wrapping_add(x << (w[0] >> 16 & 7));
                }
                t.put(w[1], v)?;
                continue;
            }
            o::TOFLOAT => {
                let a = match w[6] & 3 {
                    2 => a & 0xffff,
                    3 => a as u16 as i16 as i32 as u32,
                    _ => a,
                };
                let f = match w[6] & 1 {
                    0 => a as f32,
                    _ => a as i32 as f32,
                };
                match w[1] >> 18 & 3 {
                    0 => u32::from(f32_to_f16(f)),
                    _ => f.to_bits(),
                }
            }
            o::BFEIL => {
                let by = c & 0x7f;
                let v = if by < 32 { b >> by } else { 0 };
                a & !w[7] | v & w[7]
            }
            o::EXTR => {
                let by = c & 0x7f;
                let v = u64::from(a) | u64::from(b) << 32;
                if by < 64 { (v >> by) as u32 & w[7] } else { 0 }
            }
            o::SHL => {
                let by = c & 0x7f;
                if by < 32 { (b & w[7]) << by } else { 0 }
            }
            o::COPY => {
                for n in 0..w[6] {
                    let v = t.wide(w[2] + n)?;
                    t.put(w[1] + n, v)?;
                }
                continue;
            }
            o::LOAD => {
                let index = match w[7] {
                    0 => w[6] as i32 as i64 as u64,
                    1 => u64::from(t.wide(w[3])? as u32),
                    _ => t.wide(w[3])? as u32 as i32 as i64 as u64,
                };
                let mask = w[0] >> 20 & 15;
                let base = t.wide(w[2])?;
                let at = base.wrapping_add(index << (w[0] >> 16 & 15));
                let mut to = w[1];
                for n in (0..4).filter(|n| mask & 1 << n != 0) {
                    let va = at.wrapping_add(n << condition);
                    let shift = 8 * (va & 3);
                    let mut v = u64::from(word(va & !3));
                    if shift != 0 {
                        v |= u64::from(word((va & !3).wrapping_add(4))) << 32;
                    }
                    let v = v >> shift
                        & match condition {
                            0 => 0xff,
                            1 => 0xffff,
                            _ => 0xffff_ffff,
                        };
                    t.put(to, v)?;
                    to += (to >> 18 & 3) + 1;
                }
                continue;
            }
            o::END => return Some(()),
            _ => return None,
        };
        // The shader writes one word of a register pair too.
        let to = match w[1] >> 18 & 3 {
            2 => w[1] & !(3 << 18) | 1 << 18,
            _ => w[1],
        };
        t.put(to, u64::from(result))?;
    }
    None
}

/// The form that has the targets of `i`, whose interface `i` becomes: a module
/// that loads the tile does so whether the program does or not.
fn form_of(i: &mut Interface, bindings: &Bindings) -> Result<usize, String> {
    let mut targets: Vec<(u32, bool)> = i
        .outputs
        .iter()
        .map(|x| (x.rt, x.class == Class::Uint))
        .collect();
    targets.sort_unstable();
    // The copy of target 0 is of what the draw's pass stores.
    let loads = !i.attachments.is_empty();
    let form = FORMS
        .iter()
        .position(|f| f.targets == targets && (f.loads || !loads))
        .ok_or_else(|| {
            let names: Vec<String> = targets
                .iter()
                .map(|(rt, uint)| format!("{rt}{}", if *uint { " of integers" } else { "" }))
                .collect();
            let loads = if loads { ", loaded" } else { "" };
            format!("the render targets {}{loads}", names.join(", "))
        })?;
    if FORMS[form].loads {
        if !bindings.tile_before.contains(&0) {
            return Err("a target 0 with no copy".into());
        }
        i.attachments = i
            .outputs
            .iter()
            .map(|x| attachment(x.rt, x.class))
            .collect();
        i.outputs.iter_mut().for_each(|x| x.mask = 0xf);
        i.tile_copies = vec![Image {
            binding: TILE_COPY_BINDING,
            dim: num::DIM_2D,
            ..attachment(0, Class::Float)
        }];
    }
    Ok(form)
}

#[cfg(test)]
#[path = "general_tests.rs"]
mod tests;
