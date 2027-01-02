//! The guest's programs of a fragment job through the shader translator
//! (phase asahi GS1, card GZ6 of `hv/docs/plans/phase-asahi/GS1-GPU.md`):
//! the background program, which the render pass runs over the whole
//! framebuffer in place of GZ5's fixed program, and the end-of-tile
//! program, which the model checks is the store GZ5's write-back performs.
//!
//! The background program is named by the job's `bg` USC words
//! (`JobParameters1`, GZ6), the end-of-tile program by `eot_usc` (GZ5).
//! Each list names the main program's code and the preamble's, relative to
//! `usc_exec_base_isp`, and the uniform words: ranges of the uniform file
//! read from guest memory. The translation (`vmlab-hv-agx`, GP-c slices 1
//! and 2 for straight code) takes the code with the state it needs: which
//! render target each tile offset names (Mesa's tilebuffer layout,
//! [`target::tile_offsets`]) and the component type of each texture slot.
//!
//! Mesa's GL driver (`agx_build_bg_eot`, GW2) gives a background program
//! that loads render target `rt` its texture at slot `2 * rt`, a descriptor
//! of that render target's own memory, and an end-of-tile program the PBE
//! of render target `rt` at slot `rt`. The renderer binds the load's
//! texture to a copy of the render target as guest RAM holds it, the same
//! bytes the descriptor names. Read for facts under D3, nothing copied.
//!
//! Every value here comes from guest bytes, with bounds (GR8), and a form
//! the translation does not take is refused by name (GD8).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use vmlab_hv_agx::calls;
use vmlab_hv_agx::isa::{self, DecodeError, Instr, Kind, Op};
use vmlab_hv_agx::program::{Program, ProgramError, RunDecoder};
use vmlab_hv_agx::translate::{self, Bindings, Class, Stage};

use super::eot;
use super::prepared::{Origin, Prepared, Reached, Taker};
use super::queue::Fragment;
use super::shader_cache::ShaderCache;
use super::target::{self, Format, Target, TileStore, Tilebuffer, UscList};
use super::uat::{self, UserVm};

/// The most bytes of one program's code the model reads: the longest
/// background or end-of-tile program of Mesa's GL driver is about 0x200,
/// and the tessellator kernels of libagx are past 0x1000 (GZ19).
pub const MAX_CODE: usize = 0x10000;

/// The most bytes of a background program's part read to run it as a
/// dispatch ([`eot::dispatch`], G26 of card #2903, Q6 = O2, card #2906):
/// the generic background program of Apple's driver ends at about 0x4d000.
/// Only that run, and since G40 (card #2928) the same run of a draw's
/// fragment shader, reads past [`MAX_CODE`]; what it leaves must fit in it.
pub const MAX_RUN_CODE: usize = 0x10_0000;

/// The component type a render target's format holds in a shader.
pub fn class(format: Format) -> Class {
    match format.kind {
        2 => Class::Uint,
        3 => Class::Sint,
        _ => Class::Float,
    }
}

/// The background program of a job, translated, with what binds it.
#[derive(Clone, Debug, PartialEq)]
pub struct Background {
    pub spirv: Arc<Vec<u32>>,
    /// The uniform buffer (binding `translate::UNIFORM_BINDING`): the
    /// uniform file's halves as the uniform words fill them, 16-byte
    /// aligned.
    pub uniforms: Vec<u8>,
    /// The render targets the program writes: the output at location `rt`.
    pub outputs: Vec<u32>,
    /// Each texture the program samples: its binding and the render
    /// target it is a copy of.
    pub textures: Vec<(u32, u32)>,
    /// The samplers it samples them through (G41, card #2929), from the
    /// `Sampler` words of its list.
    pub samplers: Vec<super::draw::SamplerUse>,
    /// The outputs and textures of attachments that the render pass does
    /// not store (F3 of `GZ26b-REPORT.md`): render target numbers that no
    /// target of the job has, so the host gives them no attachment and
    /// discards what the program writes there. A texture of one is bound
    /// to an image of no contents, of the class in the second field.
    pub discarded: Vec<(u32, Class)>,
    /// G376: the places of the tile that it writes and no stored attachment
    /// has, which the draws of the pass share, and its accesses of them.
    pub places: Vec<Unstored>,
    pub accesses: Vec<TileAccess>,
    /// The program clears spilled render targets (GZ26b3): it writes their
    /// images in guest memory by address, so it takes the address table
    /// in its push constants, as a draw's shader does.
    pub push: bool,
    /// The render targets that the pass holds as sRGB in the tile and whose
    /// descriptors and end-of-tile stores do not say so (G460, [`srgb_in_tile`]).
    pub srgb: Vec<u32>,
}

/// G460 (card #3027): the targets, not sRGB by their descriptor and their
/// end-of-tile store, that `program` stores or loads as `srgba8`. The tile
/// then holds the encoded colour, which the end-of-tile program copies as it
/// is, so the host's attachment has to be sRGB. Seen with the sRGB formats
/// of macOS in the pictures of `hv/scripts/macos-m1-pictures`.
pub fn srgb_in_tile(program: &Program, targets: &[Target], tile: &Tilebuffer) -> Vec<u32> {
    let mut out: Vec<u32> = program
        .main
        .iter()
        .filter(|i| matches!(i.op, Op::StTile | Op::LdTile))
        .filter(|i| {
            isa::enum_name(isa::FORMAT, i.modifier("format").unwrap_or(0)) == Some("srgba8")
        })
        .filter_map(|i| {
            let offset = i.immediate("offset").unwrap_or(0) as u32;
            let (_, rt) = tile.offsets.iter().find(|(o, _)| *o == offset)?;
            let t = targets.iter().find(|t| t.index == *rt)?;
            (!t.format.srgb).then_some(*rt)
        })
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// The layout of tile bytes that no stored attachment has, as the tile
/// instructions name it (G376, card #3018).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TileKind {
    /// Halves: `f16`, and `i16` through 16-bit registers, the raw halves of
    /// the same tile (G45).
    Half,
    /// `u8norm`.
    Unorm8,
    /// `srgba8`.
    Srgb8,
    /// `rgb10a2`.
    Rgb10A2,
    /// Integers: the value is the format of the instruction.
    Integer(u32),
    /// Any other float format: the value is the format of the instruction.
    Float(u32),
}

impl TileKind {
    fn of(ins: &isa::Instr) -> TileKind {
        let format = ins.modifier("format").unwrap_or(0);
        let halves = match ins.op {
            Op::StTile => ins.srcs[0].size == 16,
            _ => ins.dests[0].size == 16,
        };
        match isa::enum_name(isa::FORMAT, format) {
            Some("f16") => TileKind::Half,
            Some("i16") if halves => TileKind::Half,
            Some("i8" | "i16" | "i32") => TileKind::Integer(format),
            Some("u8norm") => TileKind::Unorm8,
            Some("srgba8") => TileKind::Srgb8,
            Some("rgb10a2") => TileKind::Rgb10A2,
            _ => TileKind::Float(format),
        }
    }

    /// The class of the host attachment that holds it.
    pub fn class(self) -> Class {
        match self {
            TileKind::Integer(_) => Class::Uint,
            _ => Class::Float,
        }
    }
}

/// What a program does at a tile offset that no stored attachment has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TileAccess {
    pub offset: u32,
    pub kind: TileKind,
    /// The bytes from the offset that it reaches.
    pub bytes: u32,
    /// The program reads what the pass left there before it writes it.
    pub reads: bool,
    pub writes: bool,
    /// N2 of the review of #3018 (card #3028): the program writes the
    /// offset in more than one layout, `kind` the first. Which write is the
    /// last one of a pixel is not followed, so nothing may read it.
    pub mixed: bool,
}

/// The accesses of `program` with `st_tile` and `ld_tile` at tile offsets
/// that the job's tile map does not name: the attachments of the render
/// pass that it does not store (F3 of `GZ26b-REPORT.md`, R1 of
/// `GZ25b-REPORT.md`, GZ25d), one for each offset, in the order of the
/// code. A load at a place of the tile (G86) is not one of them. A read of
/// an offset in another layout than the program's first access of it is
/// refused by name, and so is a read after writes in two layouts.
pub fn unstored_accesses(program: &Program, tile: &Tilebuffer) -> Result<Vec<TileAccess>, String> {
    let mut out: Vec<TileAccess> = Vec::new();
    for ins in program
        .preamble
        .iter()
        .flatten()
        .chain(program.main.iter())
        .filter(|i| matches!(i.op, Op::StTile | Op::LdTile))
    {
        let offset = ins.immediate("offset").unwrap_or(0) as u32;
        let load = ins.op == Op::LdTile;
        if tile.offsets.iter().any(|(o, _)| *o == offset)
            || load && offset & translate::TILE_PLACE != 0
        {
            continue;
        }
        let kind = TileKind::of(ins);
        let components = 32 - ins.modifier("mask").unwrap_or(0).leading_zeros();
        let format = ins.modifier("format").unwrap_or(0);
        let bytes = match isa::enum_name(isa::FORMAT, format) {
            Some("i8" | "u8norm" | "s8norm" | "srgba8") => components,
            Some("i16" | "f16" | "u16norm" | "s16norm") => 2 * components,
            Some("i32") => 4 * components,
            _ => 4,
        };
        match out.iter_mut().find(|a| a.offset == offset) {
            None => out.push(TileAccess {
                offset,
                kind,
                bytes,
                reads: load,
                writes: !load,
                mixed: false,
            }),
            Some(a) => {
                if a.kind != kind && (load || a.reads) {
                    return Err(format!(
                        "it reads tile offset {offset}, which no stored attachment has, in two layouts, {:?} and {kind:?} (G376)",
                        a.kind
                    ));
                }
                if load && a.mixed {
                    return Err(format!(
                        "it reads tile offset {offset}, which no stored attachment has, as {kind:?} after it wrote it in two layouts (G376)"
                    ));
                }
                a.mixed |= a.kind != kind;
                a.bytes = a.bytes.max(bytes);
                a.writes |= !load;
            }
        }
    }
    Ok(out)
}

/// A place of the tile that no stored attachment has, and the render target
/// number that the programs of the pass know it by (G376).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unstored {
    pub offset: u32,
    pub kind: TileKind,
    pub rt: u32,
}

/// The render targets of the packed float format (G2562,
/// [`translate::Bindings::packed_float_targets`]).
pub fn packed_floats(targets: &[Target]) -> Vec<u32> {
    use target::values::{FLOAT, R11G11B10};
    targets
        .iter()
        .filter(|t| (t.format.channels, t.format.kind) == (R11G11B10, FLOAT))
        .map(|t| t.index)
        .collect()
}

/// The render targets of the packed unorm formats of 16 bits (G2554,
/// [`translate::Bindings::packed_unorm_targets`]).
pub fn packed_unorms(targets: &[Target]) -> Vec<u32> {
    let small = targets.iter().filter(|t| t.format.is_small());
    small.map(|t| t.index).collect()
}

/// The render target number of each tile offset, as `Tilebuffer::offsets`
/// has them.
type TileMap = Vec<(u32, u32)>;

/// The tile map of a program with the accesses `accesses`
/// ([`unstored_accesses`]): the stored attachments, and for each access the
/// render target number of its place. The places are the pass's: one that
/// `places` does not have takes a number that no target of the job, no
/// tile offset and no other place has, and every program of the pass finds
/// it there, so a draw reads what the background program or a draw before
/// it wrote (G376, card #3018). The host gives such a number an attachment
/// when a draw reads it ([`super::draw::Plan::unstored_reads`]), and
/// discards the writes of it when none does. Also given: the places of the
/// accesses.
pub fn unstored_map(
    accesses: &[TileAccess],
    targets: &[Target],
    tile: &Tilebuffer,
    places: &mut Vec<Unstored>,
) -> Result<(TileMap, Vec<Unstored>), String> {
    let mut map = tile.offsets.clone();
    let mut mine = Vec::new();
    for a in accesses {
        let known = places
            .iter()
            .find(|p| p.offset == a.offset && p.kind == a.kind);
        let place = match known {
            Some(p) => *p,
            None => {
                // G2713: from the offset on, and not the first that is free. The
                // number is in the module, and the draws of a pass come to
                // the places in another order from time to time: then the host
                // compiled a long shader again.
                let rt = (0..target::MAX_TARGETS)
                    .map(|n| (a.offset / 4 + n) % target::MAX_TARGETS)
                    .find(|rt| {
                        targets.iter().all(|t| t.index != *rt)
                            && tile.offsets.iter().all(|(_, r)| r != rt)
                            && places.iter().all(|p| p.rt != *rt)
                    })
                    .ok_or_else(|| {
                        format!(
                            "it uses tile offset {}, which no stored attachment has, and every render target number is a stored attachment or another such offset",
                            a.offset
                        )
                    })?;
                let p = Unstored {
                    offset: a.offset,
                    kind: a.kind,
                    rt,
                };
                places.push(p);
                p
            }
        };
        map.push((place.offset, place.rt));
        mine.push(place);
    }
    Ok((map, mine))
}

/// What the bytes of the tile that no stored attachment has hold, as the
/// programs of a pass wrote them in their order (G376): each layout has a
/// host attachment of its own, so a read is right only where the last write
/// of its bytes was in its layout at its offset.
#[derive(Clone, Debug, Default)]
pub struct Contents(Vec<TileAccess>);

impl Contents {
    /// The accesses of the next program of the pass, whose stored targets
    /// are `targets` at `tile`. A read of bytes that a stored target has, or
    /// that a program wrote in another layout, is refused by name.
    pub fn follow(
        &mut self,
        accesses: &[TileAccess],
        targets: &[Target],
        tile: &Tilebuffer,
    ) -> Result<(), String> {
        let meet =
            |a: &TileAccess, at: u32, bytes: u32| a.offset < at + bytes && at < a.offset + a.bytes;
        for a in accesses.iter().filter(|a| a.reads) {
            let stored = tile.offsets.iter().find(|(at, rt)| {
                targets.iter().any(|t| {
                    let apart = (a.offset.checked_sub(*at))
                        .is_some_and(|from| !t.format.holds(from, a.bytes));
                    t.index == *rt && meet(a, *at, t.format.tile_bytes()) && !apart
                })
            });
            if let Some((at, rt)) = stored {
                return Err(format!(
                    "a read of tile offset {} inside render target {rt} at tile offset {at} (G376)",
                    a.offset
                ));
            }
            if let Some(w) = self.0.iter().find(|w| {
                meet(a, w.offset, w.bytes) && (w.mixed || (w.offset, w.kind) != (a.offset, a.kind))
            }) {
                return Err(format!(
                    "a read of tile offset {} as {:?}, whose bytes a program of the pass wrote at tile offset {} as {:?}{} (G376)",
                    a.offset,
                    a.kind,
                    w.offset,
                    w.kind,
                    if w.mixed {
                        " and in another layout"
                    } else {
                        ""
                    }
                ));
            }
        }
        for a in accesses.iter().filter(|a| a.writes) {
            self.0.retain(|w| !meet(a, w.offset, w.bytes));
            self.0.push(*a);
        }
        Ok(())
    }
}

impl Background {
    /// Whether the program writes every pixel of `target` without reading
    /// it (GZ11e L10, F13 of `GZ11-REPORT.md`): it writes the target's
    /// output, samples no copy of it, and the render area `extent` covers
    /// the whole target. Then what guest RAM held there, and the metadata
    /// of a compressed target, is never read: the GPU clears a tile
    /// without looking at its old modes, which a buffer that Mesa takes
    /// back from its cache keeps from its earlier use.
    pub fn overwrites(&self, target: &Target, extent: (u32, u32)) -> bool {
        self.outputs.contains(&target.index)
            && !self.textures.iter().any(|(_, rt)| *rt == target.index)
            && extent.0 >= target.width
            && extent.1 >= target.height
    }
}

/// Read a list or code from the job's context: to the end of its page
/// first, as the next page need not be mapped, then a page more each time
/// `parse` does not find its end, up to `max` bytes.
fn read_parsed<T>(
    users: &mut UserVm,
    slot: u32,
    va: u64,
    max: usize,
    what: &str,
    parse: impl FnMut(&[u8]) -> Result<T, String>,
) -> Result<T, String> {
    read_parsed_bytes(users, slot, va, max, what, parse).map(|(t, _)| t)
}

/// [`read_parsed`], with the bytes that were read: those that `parse`
/// found its end in.
fn read_parsed_bytes<T>(
    users: &mut UserVm,
    slot: u32,
    va: u64,
    max: usize,
    what: &str,
    mut parse: impl FnMut(&[u8]) -> Result<T, String>,
) -> Result<(T, Vec<u8>), String> {
    let in_page = (uat::PAGE - (va & (uat::PAGE - 1))) as usize;
    let mut bytes = vec![0u8; in_page.min(max)];
    users
        .read(slot, va, &mut bytes)
        .map_err(|f| format!("{what} at {va:#x}: {f}"))?;
    loop {
        match parse(&bytes) {
            Err(why) if bytes.len() < max => {
                let at = bytes.len();
                let more = (uat::PAGE as usize).min(max - at);
                bytes.resize(at + more, 0);
                let from = va.wrapping_add(at as u64);
                // A page past the first that does not read is named with
                // what the bytes before it gave (card #2867, GPU YC5, stop
                // G16): the fault alone pointed at the start, not at the
                // page, nor at why the parse wanted more.
                users.read(slot, from, &mut bytes[at..]).map_err(|f| {
                    format!(
                        "{what} at {va:#x}: {why} in its first {at:#x} bytes, and the page at {from:#x} after them: {f}"
                    )
                })?;
            }
            other => {
                return other
                    .map(|t| (t, bytes))
                    .map_err(|why| format!("{what} at {va:#x}: {why}"));
            }
        }
    }
}

/// G24 of YC6 (card #2903, GPU YC8, Q4 = O1 of the operator), mark TR
/// (HM4): `smpf` with its `kill` flag (bit 69) in a background program is
/// taken as `smpf` without it. Mesa's table names the flag, its compiler
/// never sets it. A background
/// program writes every pixel of the tile once, so a kill could drop a
/// pixel only where the clear overwrites it. The flag is cleared on each
/// `smpf` of both parts, and the count returned. The background program
/// and, since G33 (card #2918, GPU YC12, Q10 = O1, TR), a draw's fragment
/// shader are given to this: in any other program the translation still
/// refuses `kill` (GD8), and so does it on `smpi`. In a draw the flag was
/// seen in the YC10 run q1. Mesa's packer and the applegpu table both call
/// it the kill of helper invocations, which write no pixel. Card #3680: that is
/// what it is. A real M1 draws the same with and without it (`before_sample` of
/// `hv/scripts/macos-m1-bits`, and the bit in `Spec::helpers_end` of the table).
pub fn smpf_kill_unread(program: &mut Program) -> usize {
    let mut n = 0;
    let parts = program.preamble.iter_mut().chain([&mut program.main]);
    for ins in parts.flatten().filter(|i| i.op == Op::Smpf) {
        for (name, value) in ins.mods.iter_mut() {
            if *name == "kill" && *value != 0 {
                *value = 0;
                n += 1;
            }
        }
    }
    n
}

/// The program that a USC word list names, decoded.
pub fn program(
    users: &mut UserVm,
    slot: u32,
    base: u64,
    list: &UscList,
    what: &str,
) -> Result<Program, String> {
    program_code(users, slot, base, list, what, &[]).map(|(program, _)| program)
}

/// The code of a program as it was read (GZ19b): the bytes of its main
/// part and of its preamble, each those that its decoding depends on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Code {
    pub main: Vec<u8>,
    pub preamble: Option<Vec<u8>>,
    /// Card #3483: the bytes of each function that the main part calls, by
    /// its place from the start of the main part.
    pub functions: Vec<(i64, Vec<u8>)>,
}

impl Code {
    /// Whether the functions of a main part at `main` have these bytes now.
    pub fn same_functions(&self, users: &mut UserVm, slot: u32, main: u64) -> bool {
        self.functions
            .iter()
            .all(|(at, bytes)| same_bytes(users, slot, main.wrapping_add_signed(*at), bytes))
    }

    /// The bytes of host memory that it takes.
    pub fn host_bytes(&self) -> usize {
        let functions = self.functions.iter().map(|(_, b)| b.len());
        self.main.len() + self.preamble.as_ref().map_or(0, Vec::len) + functions.sum::<usize>()
    }
}

/// [`program`], with the bytes it was decoded from: the same bytes at the
/// same addresses decode to the same program (GZ19b). `chosen`: the
/// addresses, from the USC base, of the functions that its calls through a
/// register may reach (card #3483, G2210), which only a probe finds.
pub fn program_code(
    users: &mut UserVm,
    slot: u32,
    base: u64,
    list: &UscList,
    what: &str,
    chosen: &[u32],
) -> Result<(Program, Code), String> {
    program_code_max(users, slot, base, list, what, MAX_CODE, chosen).map_err(|(why, _)| why)
}

/// [`program_code`], each part read up to `max` bytes. A refusal says
/// whether it is the bound's: a part with no `stop` within `max` bytes, or
/// one that ends inside an instruction there.
fn program_code_max(
    users: &mut UserVm,
    slot: u32,
    base: u64,
    list: &UscList,
    what: &str,
    max: usize,
    chosen: &[u32],
) -> Result<(Program, Code), (String, bool)> {
    let shader = list
        .shader
        .ok_or_else(|| (format!("{what}: the USC words name no Shader"), false))?;
    let code = |users: &mut UserVm, at: u32, part: &'static str| {
        let bound = std::cell::Cell::new(false);
        let mut decoder = RunDecoder::default();
        let read = read_parsed_bytes(
            users,
            slot,
            base.wrapping_add(u64::from(at)),
            max,
            &format!("{what}: the {part}"),
            |bytes| {
                decoder.decode(bytes, part).map_err(|e| {
                    bound.set(bytes.len() >= max && ends_short(&e));
                    e.to_string()
                })
            },
        );
        let (code, mut bytes) = read.map_err(|why| (why, bound.get()))?;
        bytes.truncate(decoder.read());
        Ok((code, bytes))
    };
    let (main, main_bytes) = code(users, shader, "main")?;
    let (preamble, preamble_bytes) = match list.preshader {
        Some(at) => {
            let (p, b) = code(users, at, "preamble")?;
            (Some(p), Some(b))
        }
        None => (None, None),
    };
    let (functions, function_bytes) =
        functions(users, slot, base, shader, &main, chosen, what).map_err(|why| (why, false))?;
    let chosen = by_code(shader, chosen, &function_bytes);
    let main = calls::place(main, shader, &functions, &chosen)
        .map_err(|e| (format!("{what}: {e}"), false))?;
    Ok((
        Program { preamble, main },
        Code {
            main: main_bytes,
            preamble: preamble_bytes,
            functions: function_bytes,
        },
    ))
}

/// The program of `code` again, as [`program_code`] gave it with the main part at
/// `shader` and the functions `chosen` (card #3698). The bytes can be from a file:
/// they are decoded, and bounded, as those of a guest: a part has at most `most`
/// bytes.
pub fn decode(code: &Code, shader: u32, chosen: &[u32], most: usize) -> Result<Program, String> {
    let part = |mut decoder: RunDecoder, bytes: &[u8], part: &'static str| {
        if bytes.len() > most {
            return Err(format!("the {part} is past {most:#x} bytes"));
        }
        decoder.decode(bytes, part).map_err(|e| e.to_string())
    };
    let main = part(RunDecoder::default(), &code.main, "main")?;
    let preamble = code.preamble.as_ref();
    let preamble = preamble
        .map(|b| part(RunDecoder::default(), b, "preamble"))
        .transpose()?;
    let bytes: usize = code.functions.iter().map(|(_, b)| b.len()).sum();
    if code.functions.len() > calls::MAX_FUNCTIONS || bytes > calls::MAX_PLACED_BYTES {
        return Err("too many functions".into());
    }
    let mut functions = calls::Functions::new();
    for (place, bytes) in &code.functions {
        let at = i64::from(shader).checked_add(*place);
        let at = at.and_then(|at| u32::try_from(at).ok());
        let at = at.ok_or("a function outside the program's 4 GiB")?;
        functions.insert(at, part(RunDecoder::function(), bytes, "function")?);
    }
    let chosen = by_code(shader, chosen, &code.functions);
    let main = calls::place(main, shader, &functions, &chosen).map_err(|e| e.to_string())?;
    Ok(Program { preamble, main })
}

/// The functions `chosen` in the order of their code, which is in `code` by its
/// place from `shader` (G2678). The guest puts them at other addresses in each
/// boot, and in the order of those the same functions would give another module,
/// which the host's driver takes seconds to build.
fn by_code(shader: u32, chosen: &[u32], code: &[(i64, Vec<u8>)]) -> Vec<u32> {
    let bytes = |to: u32| {
        let place = i64::from(to) - i64::from(shader);
        code.iter().find(|(at, _)| *at == place).map(|(_, b)| b)
    };
    let mut chosen = chosen.to_vec();
    chosen.sort_by(|a, b| bytes(*a).cmp(&bytes(*b)));
    chosen
}

/// Card #3483: the functions that `main`, the main part at `shader` from the
/// USC base, calls, those at `chosen`, and those that they call, decoded, with their bytes by
/// their place from `shader`. At most [`calls::MAX_FUNCTIONS`] of them are
/// read, with [`calls::MAX_PLACED_BYTES`] of code.
#[allow(clippy::type_complexity)]
fn functions(
    users: &mut UserVm,
    slot: u32,
    base: u64,
    shader: u32,
    main: &[Instr],
    chosen: &[u32],
    what: &str,
) -> Result<(calls::Functions, Vec<(i64, Vec<u8>)>), String> {
    let mut found = calls::Functions::new();
    let mut code = Vec::new();
    let mut left = calls::MAX_PLACED_BYTES;
    let named = |e: calls::CallError| format!("{what}: {e}");
    let mut open = calls::targets(main, shader).map_err(named)?;
    open.extend(chosen);
    while let Some(at) = open.pop() {
        if found.contains_key(&at) {
            continue;
        }
        if found.len() == calls::MAX_FUNCTIONS {
            return Err(format!(
                "{what}: more than {} functions",
                calls::MAX_FUNCTIONS
            ));
        }
        let mut decoder = RunDecoder::function();
        let (function, mut bytes) = read_parsed_bytes(
            users,
            slot,
            base.wrapping_add(u64::from(at)),
            left.min(MAX_CODE),
            &format!("{what}: a function"),
            |bytes| decoder.decode(bytes, "function").map_err(|e| e.to_string()),
        )?;
        bytes.truncate(decoder.read());
        left -= bytes.len();
        open.extend(calls::targets(&function, at).map_err(named)?);
        code.push((i64::from(at) - i64::from(shader), bytes));
        found.insert(at, function);
    }
    Ok((found, code))
}

/// Whether a decoder's refusal is that its bytes ended before the part
/// did: no `stop`, or an instruction cut off at the end.
fn ends_short(e: &ProgramError) -> bool {
    matches!(
        e,
        ProgramError::NoStop { .. }
            | ProgramError::Decode {
                source: DecodeError::Truncated { .. },
                ..
            }
    )
}

/// G26 (card #2903, GPU YC8; Q6 = O2, card #2906): a background program
/// longer than [`MAX_CODE`], read to [`MAX_RUN_CODE`] and run as a
/// dispatch on the job's uniforms and memory ([`eot::dispatch`]): the case
/// it reaches, which must fit in [`MAX_CODE`]. `loads`: how it gives back
/// the loads whose values it knows.
fn reached_case(
    users: &mut UserVm,
    slot: u32,
    long: &Prepared,
    list: &UscList,
    what: &str,
    short: String,
    loads: eot::Loads,
) -> Result<Arc<Prepared>, String> {
    let halves = uniform_halves(users, slot, list)?;
    let mut reads = Vec::new();
    let (case, run) = eot::dispatch(long, &halves, loads, &mut |va: u64, buf: &mut [u8]| {
        let read = users.read(slot, va, buf).map_err(|f| f.to_string());
        let bytes = if read.is_ok() {
            buf.to_vec()
        } else {
            Vec::new()
        };
        reads.push((va, bytes));
        read
    })
    .map_err(|why| format!("{short}; run as a dispatch: {why}"))?;
    let count = |ops: &[Op]| case.main.iter().filter(|i| ops.contains(&i.op)).count();
    log::debug!(
        "apple/agx: {what} run as a dispatch (G26, G40): {} of {} instructions kept, {:#x} of {:#x} bytes of the main part, {} run, {} loads, {} loads and {} texture registers known; the case holds {} samples, {} tile loads and {} jumps",
        run.kept,
        run.read,
        run.kept_bytes,
        run.read_bytes,
        run.steps,
        run.loads,
        run.loads_known,
        run.textures_known,
        count(&[Op::Smpf, Op::Smpi]),
        count(&[Op::LdTile]),
        count(&[Op::JmpAny, Op::JmpNone]),
    );
    let longest = case
        .preamble
        .iter()
        .chain([&case.main])
        .map(|code| code.last().map_or(0, |i| i.offset + i.len()))
        .max()
        .unwrap_or(0);
    if longest > MAX_CODE {
        return Err(format!(
            "{short}; run as a dispatch, the case it reaches is {longest:#x} bytes, past {MAX_CODE:#x}{}",
            run.unknown
                .map_or_else(String::new, |u| format!(" (from {u}, both ways)"))
        ));
    }
    let origin = long.origin().cloned().map(|origin| Origin {
        reached: Some(Arc::new(Reached {
            uniforms: halves,
            loads,
            reads,
        })),
        ..origin
    });
    Ok(Arc::new(match origin {
        Some(origin) => Prepared::decoded(case, origin),
        None => Prepared::from(case),
    }))
}

/// [`program`], from `cache` when it holds one of the same bytes (card
/// #2998).
pub(super) fn cached_program(
    users: &mut UserVm,
    slot: u32,
    base: u64,
    list: &UscList,
    what: &str,
    cache: &mut ShaderCache,
) -> Result<Arc<Prepared>, String> {
    if let Some((program, false, _)) = cache.program(users, slot, base, list, Some(&[])) {
        return Ok(program);
    }
    let (program, code) = program_code(users, slot, base, list, what, &[])?;
    Ok(cache.keep_chosen(program, code, false, &[], list.shader))
}

/// A program for a job, as [`program_or_case`] gives it.
#[derive(Debug)]
pub struct Taken {
    pub program: Arc<Prepared>,
    /// It is the case that a dispatch reaches.
    pub case: bool,
    /// The functions that its calls through a register may reach (G2210).
    pub chosen: Vec<u32>,
}

/// [`program`], and whether it is the case that a dispatch reaches: a
/// program longer than [`MAX_CODE`] is run on the job's uniforms and
/// memory, and only what the run went through is given ([`eot::dispatch`]).
/// The background program (G26, Q6 = O2) and, since G40 (card #2928, GPU
/// YC14, Q12 = O1), a draw's fragment shader are read so; [`MAX_CODE`]
/// stays the bound of every other program and of the case.
///
/// The case has no jump at all, so the host runs each of its instructions
/// at most once a thread: the bound of its loops is the run's own
/// [`eot::MAX_STEPS`], and the bound of the case is [`MAX_CODE`] bytes.
///
/// `chosen`: the functions that its calls through a register may reach
/// (G2210), or `None` for those that the cache kept it with last.
#[allow(clippy::too_many_arguments)]
pub fn program_or_case(
    users: &mut UserVm,
    slot: u32,
    base: u64,
    list: &UscList,
    what: &str,
    loads: eot::Loads,
    chosen: Option<&[u32]>,
    cache: &mut ShaderCache,
) -> Result<Taken, String> {
    // The background program asks for the values of the loads, a draw's shader
    // keeps them.
    let taker = match loads {
        eot::Loads::Values => Taker::Background,
        eot::Loads::Kept => Taker::Draw,
    };
    let whole = |program: Arc<Prepared>, chosen: Vec<u32>| Taken {
        program: program.taken_by(taker),
        case: false,
        chosen,
    };
    let case = |case: Arc<Prepared>, chosen: Vec<u32>| Taken {
        case: true,
        ..whole(case, chosen)
    };
    let kept = cache.program(users, slot, base, list, chosen);
    let chosen = chosen.unwrap_or_default().to_vec();
    let short = match kept {
        Some((program, false, chosen)) => return Ok(whole(program, chosen)),
        Some((long, true, chosen)) => {
            let short = format!("{what}: a program past {MAX_CODE:#x} bytes");
            return reached_case(users, slot, &long, list, what, short, loads)
                .map(|p| case(p, chosen));
        }
        None => match program_code_max(users, slot, base, list, what, MAX_CODE, &chosen) {
            // G473: the background program that stores where a register says
            // is run whatever its length, for the register's value.
            Ok((program, code)) if loads == eot::Loads::Values && placed_stores(&program) => {
                let long = cache.keep_chosen(program, code, true, &chosen, list.shader);
                let short = format!("{what}: a tile store placed by a register (G473)");
                return reached_case(users, slot, &long, list, what, short, loads)
                    .map(|p| case(p, chosen));
            }
            Ok((program, code)) => {
                let program = cache.keep_chosen(program, code, false, &chosen, list.shader);
                return Ok(whole(program, chosen));
            }
            Err((why, false)) => return Err(why),
            Err((short, true)) => short,
        },
    };
    let (long, code) = program_code_max(users, slot, base, list, what, MAX_RUN_CODE, &chosen)
        .map_err(|(why, _)| format!("{short}; read to {MAX_RUN_CODE:#x} bytes: {why}"))?;
    let long = cache.keep_chosen(long, code, true, &chosen, list.shader);
    reached_case(users, slot, &long, list, what, short, loads).map(|p| case(p, chosen))
}

/// Whether `program` has an `st_tile` whose samples and tile offset a
/// register holds ([`eot::tile_store_register`]).
fn placed_stores(program: &Program) -> bool {
    let parts = program.preamble.iter().chain([&program.main]);
    parts
        .flatten()
        .any(|i| eot::tile_store_register(i).is_some())
}

/// Refuse a draw's fragment shader `program`, which `what` names, when it
/// still has a tile store placed by a register (N1 of the review of card
/// #3028): the value is known only where the program was run ([`eot::dispatch`]),
/// and the store would go to the place that the instruction itself names.
pub fn no_placed_store(program: &Program, what: &str) -> Result<(), String> {
    if placed_stores(program) {
        return Err(format!(
            "{what}: a tile store placed by a register in a draw's fragment shader (G473)"
        ));
    }
    Ok(())
}

/// Whether the `len` bytes at `va` of context `slot` are `bytes`, read a
/// page at a time as [`read_parsed`] reads them; false where a page does
/// not read (GZ19b).
pub fn same_bytes(users: &mut UserVm, slot: u32, va: u64, bytes: &[u8]) -> bool {
    let mut now = vec![0u8; bytes.len()];
    let mut at = 0;
    while at < now.len() {
        let from = va.wrapping_add(at as u64);
        let in_page = (uat::PAGE - (from & (uat::PAGE - 1))) as usize;
        let end = (at + in_page).min(now.len());
        if users.read(slot, from, &mut now[at..end]).is_err() {
            return false;
        }
        at = end;
    }
    now == bytes
}

/// The USC word list at `va`, read from the job's context.
pub fn usc(users: &mut UserVm, slot: u32, va: u64, what: &str) -> Result<UscList, String> {
    let what = format!("{what}'s USC words");
    let mut list = read_parsed(users, slot, va, target::MAX_USC, &what, target::usc_list)?;
    let read = |at, bytes: &mut [u8]| {
        let read = users.read(slot, at, bytes);
        read.map_err(|f| format!("the loader reads {at:#x}: {f}"))
    };
    list.load(read)
        .map_err(|why| format!("{what} at {va:#x}: {why}"))?;
    Ok(list)
}

/// The uniform buffer the uniform words of a list fill, for a translation
/// that reads `halves` halves: each word's bytes from guest memory at its
/// half, over the constants of the list (G2577), clipped to the buffer.
pub fn uniforms(
    users: &mut UserVm,
    slot: u32,
    list: &UscList,
    halves: u32,
) -> Result<Vec<u8>, String> {
    let mut out = vec![0u8; (halves as usize * 2).next_multiple_of(16).max(16)];
    let mut put = |start: u32, bytes: &[u8]| {
        let at = start as usize * 2;
        if at < out.len() {
            let take = bytes.len().min(out.len() - at);
            out[at..at + take].copy_from_slice(&bytes[..take]);
        }
    };
    for (start, value) in &list.constants {
        put(*start, &value.to_le_bytes());
    }
    for word in &list.uniforms {
        let mut bytes = vec![0u8; word.size as usize * 2];
        users.read(slot, word.buffer, &mut bytes).map_err(|f| {
            format!(
                "the uniform word of halves {} to {} at {:#x}: {f}",
                word.start,
                word.start + word.size - 1,
                word.buffer
            )
        })?;
        put(word.start, &bytes);
    }
    Ok(out)
}

/// The halves of the uniform file that the constants (G2577) and the uniform
/// words of a list fill, each with its value: what an end-of-tile program may
/// move into a tile offset register (card #2867, GPU YC5, stop G15). A
/// half no word fills is absent, not zero.
pub fn uniform_halves(
    users: &mut UserVm,
    slot: u32,
    list: &UscList,
) -> Result<HashMap<u16, u16>, String> {
    let mut out = HashMap::new();
    for &(start, value) in &list.constants {
        out.insert(start as u16, value as u16);
        out.insert(start as u16 + 1, (value >> 16) as u16);
    }
    for word in &list.uniforms {
        let mut bytes = vec![0u8; word.size as usize * 2];
        users.read(slot, word.buffer, &mut bytes).map_err(|f| {
            format!(
                "the uniform word of halves {} to {} at {:#x}: {f}",
                word.start,
                word.start + word.size - 1,
                word.buffer
            )
        })?;
        for (i, pair) in bytes.as_chunks::<2>().0.iter().enumerate() {
            let half = word.start as usize + i;
            if let Ok(half) = u16::try_from(half) {
                out.insert(half, u16::from_le_bytes(*pair));
            }
        }
    }
    Ok(out)
}

/// The check of [`Interface::zero_levels`](vmlab_hv_agx::translate::Interface)
/// (#1890): each uniform half that an image load of the module takes as
/// its level holds 0 in `uniforms`, the buffer [`uniforms`] filled. Any
/// other level is refused by name: the module reads the image at its one
/// level.
pub fn zero_levels(uniforms: &[u8], halves: &[u16]) -> Result<(), String> {
    for &h in halves {
        let at = usize::from(h) * 2;
        let level = uniforms
            .get(at..at + 2)
            .map_or(0, |b| u16::from_le_bytes([b[0], b[1]]));
        if level != 0 {
            return Err(format!(
                "a load of a written image at level {level}, from u{}{}, not 0",
                h >> 1,
                if h & 1 == 0 { 'l' } else { 'h' }
            ));
        }
    }
    Ok(())
}

/// The background program of a fragment job that stores `targets`,
/// translated for the render pass.
pub fn background(
    users: &mut UserVm,
    slot: u32,
    fragment: &Fragment,
    targets: &[Target],
    tile: &Tilebuffer,
    cache: &mut ShaderCache,
) -> Result<Background, String> {
    let what = "the background program";
    let list = usc(
        users,
        slot,
        target::usc_words(fragment.usc_base, fragment.bg_usc),
        what,
    )?;
    let taken = program_or_case(
        users,
        slot,
        fragment.usc_base,
        &list,
        what,
        eot::Loads::Values,
        Some(&[]),
        cache,
    )?;
    let (program, reached) = (taken.program, taken.case);
    // G26b (card #2903): the USC words of the generic background program
    // name the texture slots of every case; the case the dispatch reaches
    // samples only some of them, and the rest are not bound.
    let sampled: HashSet<u32> = program
        .preamble
        .iter()
        .flatten()
        .chain(&program.main)
        .flat_map(|i| i.srcs.iter())
        .filter(|o| o.kind == Kind::Ts)
        .map(|o| o.value as u32)
        .collect();
    program.log_edits(what);
    let srgb = srgb_in_tile(&program, targets, tile);
    let target_of = |rt: u32| targets.iter().find(|t| t.index == rt);
    let accesses = unstored_accesses(&program, tile).map_err(|why| format!("{what}: {why}"))?;
    let mut places = Vec::new();
    let (map, mine) = unstored_map(&accesses, targets, tile, &mut places)
        .map_err(|why| format!("{what}: {why}"))?;
    let mut discarded: Vec<(u32, Class)> = mine.iter().map(|p| (p.rt, p.kind.class())).collect();
    // G376: the raw halves of a place are its floats (G45).
    let half_places = mine.iter().filter(|p| p.kind == TileKind::Half);
    let mut textures = Vec::new();
    for word in &list.textures {
        for ts in word.start..word.start + word.count {
            if reached && !sampled.contains(&ts) {
                continue;
            }
            let rt = ts / 2;
            match target_of(rt) {
                // G445: guest memory holds no samples of a target that takes
                // a resolve, so there is nothing of it to load.
                Some(t) if ts % 2 == 0 && t.view.resolve.is_some() && sampled.contains(&ts) => {
                    return Err(format!(
                        "{what}: it loads render target {rt}, whose samples the pass only resolves (G445)"
                    ));
                }
                Some(t) if ts % 2 == 0 && t.view.resolve.is_some() => {}
                Some(t) if ts % 2 == 0 => textures.push((ts, class(t.format))),
                // F3 of GZ26b, and S3 of GZ31h: the load of an attachment
                // that the job does not store (Mesa's `hk_build_bg_eot`
                // loads each attachment of load op LOAD, stored or not).
                // Its writes are discarded, so what it samples is never
                // seen: an image of no contents. The class only has to be
                // the one the host makes that image of, which is the
                // class `discarded` holds for the number. A number that
                // has none takes the class of the discarded writes, the
                // first one where several attachments of different
                // classes are loaded and not stored (S3), else float.
                None if ts % 2 == 0 && rt < target::MAX_TARGETS => {
                    let class = match discarded.iter().find(|(r, _)| *r == rt) {
                        Some((_, c)) => *c,
                        None => {
                            let c = accesses.first().map_or(Class::Float, |a| a.kind.class());
                            discarded.push((rt, c));
                            c
                        }
                    };
                    textures.push((ts, class));
                }
                _ => {
                    return Err(format!(
                        "{what}: texture slot {ts} is not the load of a stored render target"
                    ));
                }
            }
        }
    }
    let samplers =
        super::draw::program_samplers(users, slot, &list, &Default::default(), false, &program);
    let pixel_samplers = super::draw::pixel_samplers(&samplers);
    let bindings = Bindings {
        planes: false,
        textures,
        tile: map,
        samples: tile.samples,
        varyings: Vec::new(),
        tile_place: None,
        tile_before: Vec::new(),
        uvs_point_size: None,
        uvs_layer: None,
        uvs_clip: None,
        position: Default::default(),
        uvs_outputs: 0,
        uvs_halves: None,
        places: None,
        uvs_varyings: false,
        // GZ26b3: a clear of a 32-bit float target copies the words.
        float_targets: targets
            .iter()
            .filter(|t| t.format.is_word_float())
            .map(|t| t.index)
            .collect(),
        packed_float_targets: packed_floats(targets),
        packed_unorm_targets: packed_unorms(targets),
        // GZ28e: the clear of a signed integer target writes signed.
        sint_targets: targets
            .iter()
            .filter(|t| class(t.format) == Class::Sint)
            .map(|t| t.index)
            .collect(),
        // The background program stores every component.
        target_components: Vec::new(),
        // G45: the raw halves of a clear of a 16-bit float target.
        half_targets: targets
            .iter()
            .filter(|t| t.format.has_half_tile())
            .map(|t| t.index)
            .chain(half_places.map(|p| p.rt))
            .collect(),
        local_size: [0; 3],
        heap_samplers: 0,
        pixel_samplers,
        // A background program samples its picture pixel for pixel.
        nearest: Default::default(),
        cubic: Default::default(),
        bound_samplers: 0,
        images: Vec::new(),
        image_loads: Vec::new(),
        local_bytes: 0,
        // GZ26b3: the images of the spilled render targets it clears, by
        // address, from the table of `hk_usc_upload_spilled_rt_descs`.
        address_images: super::draw::spilled_images(users, slot, &list, &program, what)?,
        image_words: false,
        computed: Default::default(),
        missed_keys: false,
        table_classes: Vec::new(),
        computed_pbes: Vec::new(),
        computed_loads: Vec::new(),
        count_steps: false,
        mark_writes: true,
        resumes: false,
        imageblock: None,
        point_coord: Default::default(),
        null_textures: Vec::new(),
        native_halves: false,
        native_half_fma: false,
        call_words: false,
        copies_apart: false,
        tile_threads: false,
        quads: false,
        bound_textures: Vec::new(),
        zs_tests: None,
        uniform_values: Vec::new(),
    };
    let t = cache
        .translate(&program, Stage::Fragment, &bindings)
        .map_err(|e| {
            super::draw::log_program(what, "refused", &program);
            format!("{what}: {e}")
        })?;
    if t.interface.stores {
        super::draw::log_program(what, "stores", &program);
    }
    let outputs = t.interface.outputs.iter().map(|o| o.rt).collect();
    for o in &t.interface.outputs {
        if discarded.iter().any(|(rt, _)| *rt == o.rt) {
            continue;
        }
        let format = target_of(o.rt).map(|t| t.format);
        if format.map(class) != Some(o.class) {
            return Err(format!(
                "{what}: it writes render target {} as {:?}, which is {format:?}",
                o.rt, o.class
            ));
        }
    }
    if !t.interface.tiles.is_empty() || !t.interface.images.is_empty() {
        return Err(format!("{what}: it reads the tile or writes an image"));
    }
    // GZ26b3: only the clear of a spilled render target reaches guest
    // memory, through the address table alone.
    let push = t.interface.stores;
    if t.interface.push_bytes != 0 && (!push || t.interface.push_bytes != translate::PUSH_BYTES) {
        return Err(format!(
            "{what}: it reads guest memory by address, other than to clear a spilled render target"
        ));
    }
    // GZ26b2b: a layered render pass's load samples the layer of the tile
    // from a 2D array, and the host binds one exactly then.
    if let Some(i) = t
        .interface
        .textures
        .iter()
        .find(|i| i.arrayed != tile.layered)
    {
        return Err(format!(
            "{what}: texture slot {} is {}arrayed in a render pass of {}",
            i.slot,
            if i.arrayed { "" } else { "not " },
            if tile.layered { "layers" } else { "one layer" }
        ));
    }
    // GZ26b2c: a multisampled render pass's load fetches a sample from a
    // multisampled image, and the host binds one exactly then.
    let ms = tile.samples > 1;
    if let Some(i) = t.interface.textures.iter().find(|i| i.ms != ms) {
        return Err(format!(
            "{what}: texture slot {} is {}multisampled in a render pass of {} sample(s)",
            i.slot,
            if i.ms { "" } else { "not " },
            tile.samples
        ));
    }
    let samplers = super::draw::background_samplers(users, slot, &list, &t.interface)
        .map_err(|e| format!("{what}, {e}"))?;
    let uniforms = uniforms(users, slot, &list, t.interface.uniform_halves)?;
    if push {
        log::debug!(
            "apple/agx: {what}: the uniforms: {}",
            super::draw::hex(&uniforms)
        );
    }
    let textures = t
        .interface
        .textures
        .iter()
        .map(|i| (i.binding, i.slot / 2))
        .collect();
    Ok(Background {
        srgb,
        spirv: t.spirv,
        uniforms,
        outputs,
        textures,
        samplers,
        discarded,
        places,
        accesses,
        push,
    })
}

/// The end-of-tile program of a fragment job, translated, and checked to be
/// the store of GZ5's write-back: it writes the tile of each of `targets`
/// into that target's own PBE, and nothing else. The write-back performs
/// the store, and the harness of GD5 shows that the translation of each of
/// Mesa's end-of-tile programs computes that store (E of `tests/bg_eot.rs`).
///
/// The generic end-of-tile program of Apple's driver (card #2897, GPU YC7,
/// stop G15b) loads its offsets and slots from memory, which the
/// translation's dispatch has no address table for. A program whose
/// stores are not constants is run as a program instead ([`stores`]), and
/// the stores it reaches are checked the same way: each target's tile
/// stored once, from the tile offset the job's tilebuffer gives it, into
/// its own slot.
pub fn end_of_tile(
    users: &mut UserVm,
    slot: u32,
    fragment: &Fragment,
    targets: &[Target],
    tile: &Tilebuffer,
    cache: &mut ShaderCache,
) -> Result<(), String> {
    let what = "the end-of-tile program";
    let list = usc(
        users,
        slot,
        target::usc_words(fragment.usc_base, fragment.eot_usc),
        what,
    )?;
    let program = cached_program(users, slot, fragment.usc_base, &list, what, cache)?;
    let halves = uniform_halves(users, slot, &list)?;
    // G2052: the program also stores an attachment that the pass does not
    // keep, so the check is on its other stores.
    if !tile.dropped.is_empty() {
        let mut stores =
            stores(users, slot, &program, &halves).map_err(|why| format!("{what}: {why}"))?;
        stores.retain(|s| !tile.dropped.contains(&s.slot));
        return generic_stores(&stores, targets, tile).map_err(|why| format!("{what}: {why}"));
    }
    let mut uniform_values: Vec<(u16, u16)> = halves.iter().map(|(h, v)| (*h, *v)).collect();
    uniform_values.sort_unstable();
    let bindings = Bindings {
        planes: false,
        textures: Vec::new(),
        tile: tile.offsets.clone(),
        samples: tile.samples,
        varyings: Vec::new(),
        tile_place: None,
        tile_before: Vec::new(),
        uvs_point_size: None,
        uvs_layer: None,
        uvs_clip: None,
        position: Default::default(),
        uvs_outputs: 0,
        uvs_halves: None,
        places: None,
        uvs_varyings: false,
        float_targets: Vec::new(),
        half_targets: Vec::new(),
        packed_float_targets: Vec::new(),
        packed_unorm_targets: Vec::new(),
        sint_targets: Vec::new(),
        target_components: Vec::new(),
        heap_samplers: 0,
        pixel_samplers: Vec::new(),
        nearest: Default::default(),
        cubic: Default::default(),
        bound_samplers: 0,
        local_size: [0; 3],
        images: Vec::new(),
        image_loads: Vec::new(),
        local_bytes: 0,
        address_images: Vec::new(),
        image_words: false,
        computed: Default::default(),
        missed_keys: false,
        table_classes: Vec::new(),
        computed_pbes: Vec::new(),
        computed_loads: Vec::new(),
        count_steps: false,
        mark_writes: false,
        resumes: false,
        imageblock: None,
        point_coord: Default::default(),
        null_textures: Vec::new(),
        native_halves: false,
        native_half_fma: false,
        call_words: false,
        copies_apart: false,
        tile_threads: false,
        quads: false,
        bound_textures: Vec::new(),
        zs_tests: None,
        uniform_values,
    };
    let made = cache.translate_store(&program, &bindings);
    let t = match made.as_ref() {
        Ok(t) => t,
        // A program whose stores are constants is the translation's.
        Err(e) if tile_stores(&program, &halves).is_ok() => return Err(format!("{what}: {e}")),
        Err(e) => {
            let run = eot::run(&program, &halves, &mut |va: u64, buf: &mut [u8]| {
                users.read(slot, va, buf).map_err(|f| f.to_string())
            })
            .map_err(|why| format!("{what}: {e}; run as a program: {why}"))?;
            return generic_stores(&run.stores, targets, tile)
                .map_err(|why| format!("{what}: {why}"));
        }
    };
    if t.interface.push_bytes != 0 {
        return Err(format!("{what}: it reads guest memory by address"));
    }
    let mut stored: Vec<u32> = targets.iter().map(|t| t.index).collect();
    stored.sort_unstable();
    let mut images: Vec<u32> = t
        .interface
        .images
        .iter()
        .map(|i| target::target_of_slot(i.slot, tile.samples).unwrap_or(i.slot))
        .collect();
    images.sort_unstable();
    let mut tiles: Vec<u32> = t.interface.tiles.iter().map(|i| i.slot).collect();
    tiles.sort_unstable();
    if images != stored || tiles != stored {
        return Err(format!(
            "{what}: it stores the tiles of render targets {tiles:?} into images {images:?}, not render targets {stored:?} each into its own"
        ));
    }
    Ok(())
}

/// The check of [`end_of_tile`] on the stores a run reached: each of
/// `targets` stored exactly once, from the tile offset that `tile` gives
/// it, into the texture slot of its own index, and no other store.
fn generic_stores(
    stores: &[TileStore],
    targets: &[Target],
    tile: &Tilebuffer,
) -> Result<(), String> {
    let mut stored: Vec<u32> = targets.iter().map(|t| t.index).collect();
    stored.sort_unstable();
    let slot = |s: &TileStore| target::target_of_slot(s.slot, tile.samples).unwrap_or(s.slot);
    let mut slots: Vec<u32> = stores.iter().map(slot).collect();
    slots.sort_unstable();
    if slots != stored {
        return Err(format!(
            "run as a program, it stores into texture slots {slots:?}, not render targets {stored:?} each once"
        ));
    }
    for s in stores {
        let rt = tile
            .offsets
            .iter()
            .find(|(o, _)| *o == s.offset)
            .map(|(_, rt)| *rt);
        if rt != Some(slot(s)) {
            return Err(format!(
                "run as a program, it stores tile offset {} into texture slot {}, and that offset is {}",
                s.offset,
                s.slot,
                rt.map_or_else(
                    || "no render target's".to_string(),
                    |rt| format!("render target {rt}'s")
                )
            ));
        }
    }
    Ok(())
}

/// The stores of a job's end-of-tile program: [`tile_stores`], whose
/// offsets are constants, else the program run for one thread over the
/// job's memory ([`eot::run`], G15b of card #2897). Where both refuse, the
/// refusal names both.
pub fn stores(
    users: &mut UserVm,
    slot: u32,
    program: &Program,
    uniforms: &HashMap<u16, u16>,
) -> Result<Vec<TileStore>, String> {
    let why = match tile_stores(program, uniforms) {
        Ok(stores) => return Ok(stores),
        Err(why) => why,
    };
    let run = eot::run(program, uniforms, &mut |va: u64, buf: &mut [u8]| {
        users.read(slot, va, buf).map_err(|f| f.to_string())
    })
    .map_err(|run| format!("{why}; run as a program: {run}"))?;
    log::debug!(
        "apple/agx: the end-of-tile program run as a program: {} instructions, {} loads, {} imgwblk reached, {} stores",
        run.steps,
        run.loads,
        run.reached,
        run.stores.len()
    );
    Ok(run.stores)
}

/// The stores of an end-of-tile program (GZ26b): each `imgwblk`, with the
/// tile offset its first source names. Mesa's end-of-tile programs, of
/// both drivers, load each offset into a register with `ldimm` right
/// before the store (the corpus of `tests/bg_eot.rs`): an offset that is
/// not such a constant is refused by name, as is a store through anything
/// but a texture state slot or of a dimension other than `2d`, `2d_ms` and
/// `2d_array`, the last a layered render pass's (GZ26b2b).
///
/// The preamble runs once and the main program once per tile, and the
/// main program does not start with the preamble's registers (reviewer
/// note F1 of #1845): each part has its own map, and a main-program store
/// whose offset register only the preamble set is refused by name.
///
/// Apple's driver of 13.5 moves the offset from a uniform half instead
/// (`mov r0l, u<n>`, card #2867, GPU YC5, stop G15): a `mov` of uniform
/// halves that the job's uniform words fill (`uniforms`, from
/// [`uniform_halves`]) is a constant too. Its generic end-of-tile program,
/// which loads the offset from memory, is refused here, naming the
/// instruction that wrote the register, and run as a program by
/// [`stores`] (card #2897, GPU YC7, stop G15b).
pub fn tile_stores(
    program: &Program,
    uniforms: &HashMap<u16, u16>,
) -> Result<Vec<TileStore>, String> {
    let mut out = Vec::new();
    let mut preamble_set: HashSet<u16> = HashSet::new();
    let parts = program
        .preamble
        .iter()
        .map(|code| (code, true))
        .chain(std::iter::once((&program.main, false)));
    for (code, in_preamble) in parts {
        let mut known: HashMap<u16, u16> = HashMap::new();
        // The last instruction that wrote each half, for the refusal.
        let mut writer: HashMap<u16, (Op, usize)> = HashMap::new();
        for ins in code {
            for d in ins.dests.iter().filter(|d| d.kind == Kind::Reg) {
                if in_preamble {
                    preamble_set.extend(d.halves());
                }
                for h in d.halves() {
                    writer.insert(h, (ins.op, ins.offset));
                }
            }
            match ins.op {
                Op::Mov
                    if ins.dests.first().is_some_and(|d| d.kind == Kind::Reg)
                        && ins.srcs.first().is_some_and(|s| s.kind == Kind::Uniform) =>
                {
                    let (d, s) = (ins.dests[0], ins.srcs[0]);
                    let from: Option<Vec<u16>> =
                        s.halves().map(|h| uniforms.get(&h).copied()).collect();
                    for (i, h) in d.halves().enumerate() {
                        match from.as_ref().and_then(|v| v.get(i)) {
                            Some(&v) if d.size == s.size => known.insert(h, v),
                            _ => known.remove(&h),
                        };
                    }
                }
                Op::Ldimm16 | Op::Ldimm32 | Op::Mov
                    if ins.dests.first().is_some_and(|d| d.kind == Kind::Reg) =>
                {
                    let d = ins.dests[0];
                    let value = match ins.op {
                        Op::Mov => ins
                            .srcs
                            .first()
                            .filter(|s| s.kind == Kind::Imm)
                            .map(|s| s.value as u64),
                        _ => ins.immediate("imm"),
                    };
                    for (i, h) in d.halves().enumerate() {
                        match value {
                            Some(v) => known.insert(h, (v >> (16 * i)) as u16),
                            None => known.remove(&h),
                        };
                    }
                }
                Op::Imgwblk => {
                    let (offset, texture) = (ins.srcs[0], ins.srcs[2]);
                    let at = ins.offset;
                    // G2833 (card #3680): the instruction can hold the offset.
                    let value = match offset.kind {
                        Kind::Imm => Some(offset.value as u16),
                        _ => known.get(&(offset.value as u16)).copied(),
                    };
                    let Some(value) = value else {
                        if !in_preamble && preamble_set.contains(&(offset.value as u16)) {
                            return Err(format!(
                                "the imgwblk at +{at:#x} of the main program: a tile offset register set only in the preamble, whose registers the main program does not keep"
                            ));
                        }
                        let by = match writer.get(&(offset.value as u16)) {
                            Some((op, at)) => format!("{op:?} at +{at:#x} wrote it"),
                            None => "nothing before it in its part wrote it".into(),
                        };
                        return Err(format!(
                            "the imgwblk at +{at:#x}: a tile offset that is not a constant loaded before it ({by})"
                        ));
                    };
                    if texture.kind != Kind::Ts {
                        return Err(format!(
                            "the imgwblk at +{at:#x}: a store through no texture state slot"
                        ));
                    }
                    let (ms, layered) =
                        match isa::enum_name(isa::DIM, ins.modifier("dim").unwrap_or(0)) {
                            Some("2d") => (false, false),
                            Some("2d_ms") => (true, false),
                            Some("2d_array") => (false, true),
                            // GZ26b2d: a layered multisampled render pass.
                            Some("2d_ms_array") => (true, true),
                            other => {
                                return Err(format!(
                                    "the imgwblk at +{at:#x}: dimension {}",
                                    other.unwrap_or("?")
                                ));
                            }
                        };
                    let format = isa::enum_name(isa::FORMAT, ins.modifier("format").unwrap_or(0))
                        .unwrap_or("?");
                    out.push(TileStore {
                        offset: u32::from(value),
                        slot: texture.value as u32,
                        format,
                        ms,
                        layered,
                    });
                }
                _ => {
                    for d in ins.dests.iter().filter(|d| d.kind == Kind::Reg) {
                        for h in d.halves() {
                            known.remove(&h);
                        }
                    }
                }
            }
        }
    }
    Ok(out)
}

/// The tilebuffer of a fragment job (GZ26b): its end-of-tile program's
/// stores ([`tile_stores`]) over the render targets its PBEs name, which
/// takes the sRGB of each target from the format of its store
/// ([`target::tilebuffer`]).
pub fn tilebuffer(
    users: &mut UserVm,
    slot: u32,
    fragment: &Fragment,
    targets: &mut [Target],
) -> Result<Tilebuffer, String> {
    let what = "the end-of-tile program";
    let list = usc(
        users,
        slot,
        target::usc_words(fragment.usc_base, fragment.eot_usc),
        what,
    )?;
    let program = program(users, slot, fragment.usc_base, &list, what)?;
    let uniforms = uniform_halves(users, slot, &list)?;
    let mut stores =
        stores(users, slot, &program, &uniforms).map_err(|why| format!("{what}: {why}"))?;
    let null = null_slots(users, slot, &list, stores.iter().map(|s| s.slot))?;
    stores.retain(|s| !null.contains(&s.slot));
    let mut tile = target::tilebuffer(targets, &stores)?;
    tile.dropped = null;
    Ok(tile)
}

/// G2052 (card #3484), mark TR: whether `pbe` is the descriptor of an
/// attachment that the pass does not store. In the setup window of 27.3.1 the
/// passes that have it have no background program either, and their
/// end-of-tile program is the one that other passes store their target with.
/// Its 24 bytes are zeros, which name one pixel at address 0. The guest maps
/// nothing there, so the store reaches no memory and is dropped. Where a
/// context maps address 0 the descriptor is not taken for this one, and is
/// refused by its dimension.
pub fn is_null_target(users: &mut UserVm, slot: u32, pbe: &[u8]) -> bool {
    pbe.iter().all(|b| *b == 0) && users.read(slot, 0, &mut [0u8; 1]).is_err()
}

/// Those of the texture slots `stored` whose descriptor in `list` is
/// [`is_null_target`].
fn null_slots(
    users: &mut UserVm,
    slot: u32,
    list: &UscList,
    stored: impl Iterator<Item = u32>,
) -> Result<Vec<u32>, String> {
    let mut null = Vec::new();
    for index in stored {
        let word = list
            .textures
            .iter()
            .find(|w| (w.start..w.start + w.count).contains(&index));
        let Some(word) = word else { continue };
        let at = word.buffer + u64::from(index - word.start) * target::PBE_SIZE;
        let mut pbe = [0u8; target::PBE_SIZE as usize];
        users
            .read(slot, at, &mut pbe)
            .map_err(|f| format!("the PBE at {at:#x}: {f}"))?;
        if is_null_target(users, slot, &pbe) {
            null.push(index);
        }
    }
    Ok(null)
}
