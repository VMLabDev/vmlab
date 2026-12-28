//! Tile accesses that name their place in registers, where the registers hold
//! the invocation's own place (G2556, card #3640).
//!
//! A tile function that reads and writes the pixel it runs for compiles to an
//! `ld_tile` with [`TILE_PLACE`] and an `st_tile` with `explicit_coords`, both
//! at a pair of 16-bit registers that an `mfsr` of `thread_in_threadgroup_x`
//! and one of `_y` filled. That place is the own pixel of a program drawn as
//! one rectangle a tile, so the access is the one without the place.

use super::TILE_PLACE;
use super::flow::is_flow;
use super::live::writes;
use crate::isa::{Instr, Kind, Op};
use crate::program::Program;

/// The special registers `thread_in_threadgroup_x` and `_y`.
const IN_THREADGROUP: [u32; 2] = [48, 49];

/// Takes the place off each access of the tile in the main part whose
/// coordinate surely holds the invocation's own place, and gives their count.
/// Any other access keeps its place, for the translation to judge.
pub fn own_pixel(program: &mut Program) -> usize {
    let own: Vec<usize> = (0..program.main.len())
        .filter(|&at| names_own_pixel(&program.main, at))
        .collect();
    for &at in &own {
        let ins = &mut program.main[at];
        for (name, value) in &mut ins.imms {
            if *name == "offset" {
                *value &= !u64::from(TILE_PLACE);
            }
        }
        for (name, value) in &mut ins.mods {
            if *name == "explicit_coords" {
                *value = 0;
            }
        }
    }
    own.len()
}

fn names_own_pixel(code: &[Instr], at: usize) -> bool {
    let ins = &code[at];
    let offset = ins.immediate("offset").unwrap_or(0);
    let (coord, placed) = match ins.op {
        Op::LdTile => (ins.srcs[0], offset & u64::from(TILE_PLACE) != 0),
        Op::StTile => (ins.srcs[1], ins.modifier("explicit_coords") == Some(1)),
        _ => return false,
    };
    // Bits that move the place from the one in the registers (G86, G2473).
    let moved = ["x1", "y1", "y16"]
        .iter()
        .any(|m| ins.modifier(m).unwrap_or(0) != 0);
    if !placed || moved || coord.kind != Kind::Reg || coord.size != 16 {
        return false;
    }
    let halves: Vec<u16> = coord.halves().collect();
    halves.len() == 2
        && halves
            .iter()
            .zip(IN_THREADGROUP)
            .all(|(half, sr)| holds(code, at, *half, sr))
}

/// Whether register half `half` holds special register `sr` at instruction
/// `at`: its last write before is the `mfsr`, with no control flow since the
/// start of the program, or the `mfsr`s are its only writes and the first of
/// them is ahead of any control flow.
fn holds(code: &[Instr], at: usize, half: u16, sr: u32) -> bool {
    let reads_sr = |i: &Instr| i.op == Op::Mfsr && i.modifier("sr") == Some(sr);
    let flow = |i: &Instr| is_flow(i.op) || matches!(i.op, Op::Call | Op::CallReg | Op::Ret);
    let written = |i: &&Instr| writes(i).has(half);
    if !code[..at].iter().any(flow) {
        return code[..at].iter().rev().find(written).is_some_and(reads_sr);
    }
    code[..at]
        .iter()
        .take_while(|i| !flow(i))
        .any(|i| written(&i))
        && code.iter().filter(written).all(reads_sr)
}
