//! Slice 2 of GP-c: a shader binary as its parts, each a run of
//! instructions that ends at `stop`.
//!
//! A part may hold control flow (GZ8): its jumps stay inside it, and Mesa's
//! compiler writes one `stop`, at the end, so the part still ends at the
//! first `stop`. How the control flow is translated is
//! [`crate::translate`]'s. In a part with no control flow instruction every
//! instruction runs for every thread, and `r0l`, the nesting counter of the
//! control flow instructions (GF12), is an ordinary register: Mesa's
//! compiler allocates it to values of programs that have no control flow,
//! such as the pixel coordinate in the background programs of a load.
//!
//! A `stop` inside control flow does not end its part (GZ16b): Mesa's
//! `libagx` asserts (in the address arithmetic of an image atomic, for one)
//! end the threads that fail them with a `stop` under an `if`, and the part
//! goes on after it. Such a `stop` is followed by a control flow
//! instruction that closes or flips its selection (`pop_exec`, `else`,
//! `while`, `jmp_exec_any`), which neither trap padding nor the start of a
//! preamble is (`conditional_stop`).
//!
//! After the `stop` of a part, up to the next part or the end of the binary,
//! the bytes are `trap` padding, then zero bytes where the next part is
//! aligned. Mesa's compiler puts the main program first
//! and the preamble after it, at an aligned offset; either order is taken.

use crate::isa::{DecodeError, Instr, Op, decode_one};

/// Why a binary is not straight code of the table.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProgramError {
    #[error("{part}: {source}")]
    Decode {
        part: &'static str,
        source: DecodeError,
    },
    #[error("{part}: the code ends with no stop")]
    NoStop { part: &'static str },
    #[error("{part}: offset {offset:#x} after the stop is not trap padding")]
    Padding { part: &'static str, offset: usize },
    #[error(
        "the preamble at {preamble:#x} and the main program at {main:#x} overlap or leave the binary"
    )]
    Layout { preamble: usize, main: usize },
}

/// A program of the GPU: the preamble, run once for a draw to fill uniform
/// registers, and the main program, run for each thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    pub preamble: Option<Vec<Instr>>,
    pub main: Vec<Instr>,
}

/// Whether the instruction at `offset` of `code`, after a `stop`, closes or
/// flips a selection: then the `stop` was inside control flow and the part
/// goes on (GZ16b).
fn conditional_stop(code: &[u8], offset: usize) -> bool {
    matches!(
        decode_one(code, offset).map(|i| i.op),
        Ok(Op::PopExec
            | Op::ElseIcmp
            | Op::ElseFcmp
            | Op::WhileIcmp
            | Op::WhileFcmp
            | Op::JmpAny)
    )
}

/// Decode one part: instructions up to and including `stop`, then trap
/// padding to the end of `code`.
pub fn decode_part(code: &[u8], part: &'static str) -> Result<Vec<Instr>, ProgramError> {
    let mut out = Vec::new();
    let mut offset = 0;
    while offset < code.len() {
        let ins =
            decode_one(code, offset).map_err(|source| ProgramError::Decode { part, source })?;
        offset += ins.len();
        let stop = ins.op == Op::Stop && !conditional_stop(code, offset);
        out.push(ins);
        if stop {
            while offset < code.len() {
                match decode_one(code, offset) {
                    Ok(t) if t.op == Op::Trap => offset += t.len(),
                    _ => break,
                }
            }
            if let Some(nonzero) = code[offset..].iter().position(|b| *b != 0) {
                return Err(ProgramError::Padding {
                    part,
                    offset: offset + nonzero,
                });
            }
            return Ok(out);
        }
    }
    Err(ProgramError::NoStop { part })
}

/// A program from its two pieces of guest memory (GZ7b): the code that the
/// USC words' `SHADER` word names, the main part (for a linked shader of the
/// GL driver: prolog, main part and epilog in one run), and the code that
/// their `PRESHADER` word names, the preamble of the main part. Each piece
/// is one part, up to its `stop` and the padding after it.
pub fn from_parts(main: &[u8], preamble: Option<&[u8]>) -> Result<Program, ProgramError> {
    Ok(Program {
        preamble: preamble.map(|p| decode_part(p, "preamble")).transpose()?,
        main: decode_part(main, "main")?,
    })
}

/// Decode a binary whose main program starts at `main` and whose preamble,
/// when it has one, starts at `preamble`.
pub fn decode_program(
    binary: &[u8],
    preamble: Option<usize>,
    main: usize,
) -> Result<Program, ProgramError> {
    let end = binary.len();
    let (main_end, preamble) = match preamble {
        Some(p) if p == main || p >= end || main >= end => {
            return Err(ProgramError::Layout { preamble: p, main });
        }
        Some(p) if p < main => (end, Some(decode_part(&binary[p..main], "preamble")?)),
        Some(p) => (p, Some(decode_part(&binary[p..], "preamble")?)),
        None => (end, None),
    };
    let main = decode_part(binary.get(main..main_end).unwrap_or(&[]), "main")?;
    Ok(Program { preamble, main })
}

/// Decode one part of code in guest memory, where its end is not known:
/// instructions up to and including `stop`. What follows the stop is not
/// read (in a binary of Mesa's the preamble follows the main program), and
/// code that ends with no stop in `code` is refused.
pub fn decode_run(code: &[u8], part: &'static str) -> Result<Vec<Instr>, ProgramError> {
    let mut out = Vec::new();
    let mut offset = 0;
    while offset < code.len() {
        let ins =
            decode_one(code, offset).map_err(|source| ProgramError::Decode { part, source })?;
        offset += ins.len();
        let stop = ins.op == Op::Stop && !conditional_stop(code, offset);
        out.push(ins);
        if stop {
            return Ok(out);
        }
    }
    Err(ProgramError::NoStop { part })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn a_part_ends_at_stop_and_trap_padding_follows() {
        let code = hex("7e01840980000901000210fc0003880008000000");
        let part = decode_part(&code, "main").unwrap();
        let ops: Vec<Op> = part.iter().map(|i| i.op).collect();
        assert_eq!(ops, [Op::Mov, Op::StTile, Op::Stop]);
    }

    #[test]
    fn a_run_ends_at_stop_and_reads_nothing_after_it() {
        let code = hex("7e01840980000901000210fc000388007e0184098000");
        let run = decode_run(&code, "main").unwrap();
        let ops: Vec<Op> = run.iter().map(|i| i.op).collect();
        assert_eq!(ops, [Op::Mov, Op::StTile, Op::Stop]);
        assert_eq!(
            decode_run(&code[..6], "main"),
            Err(ProgramError::NoStop { part: "main" })
        );
    }

    #[test]
    fn a_part_without_stop_is_refused() {
        let code = hex("7e0184098000");
        assert_eq!(
            decode_part(&code, "main"),
            Err(ProgramError::NoStop { part: "main" })
        );
    }

    #[test]
    fn code_after_the_stop_is_refused() {
        let code = hex("88007e0184098000");
        assert_eq!(
            decode_part(&code, "main"),
            Err(ProgramError::Padding {
                part: "main",
                offset: 2
            })
        );
    }

    #[test]
    fn control_flow_decodes_inside_a_part() {
        // jmp_any -634, then stop.
        let code = hex("00c086fdffff8800");
        let part = decode_part(&code, "main").unwrap();
        let ops: Vec<Op> = part.iter().map(|i| i.op).collect();
        assert_eq!(ops, [Op::JmpAny, Op::Stop]);
    }

    #[test]
    fn a_preamble_comes_before_or_after_the_main_program() {
        let code = hex("c500c03d0080100088000800080008007e000c098000880008000800");
        let p = decode_program(&code, Some(0), 16).unwrap();
        assert_eq!(p.preamble.unwrap().len(), 2);
        assert_eq!(p.main.len(), 2);
        let p = decode_program(&code, Some(16), 0).unwrap();
        assert_eq!(p.main[0].op, Op::UniformStore);
        assert_eq!(p.preamble.unwrap()[0].op, Op::Mov);
        assert_eq!(
            decode_program(&code, Some(16), 16),
            Err(ProgramError::Layout {
                preamble: 16,
                main: 16
            })
        );
    }
}
