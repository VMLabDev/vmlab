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
//! preamble is (`conditional_stop`). G82 and G53 (card #2957): what follows
//! the program of another compiler in memory is any bytes, which can look
//! like one of the four by chance. So a `stop` goes on only where the part
//! has a selection open ([`selections`]); with none open it is the end.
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
    #[error("{part}: the code of a function ends with no return")]
    NoReturn { part: &'static str },
    #[error("{part}: offset {offset:#x} after the stop is not trap padding")]
    Padding { part: &'static str, offset: usize },
    #[error(
        "the preamble at {preamble:#x} and the main program at {main:#x} overlap or leave the binary"
    )]
    Layout { preamble: usize, main: usize },
}

/// A program of the GPU: the preamble, run once for a draw to fill uniform
/// registers, and the main program, run for each thread.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Program {
    pub preamble: Option<Vec<Instr>>,
    pub main: Vec<Instr>,
}

/// The nesting of the selections open after `ins`, with `open` before it:
/// an `if` opens its `nest`, a `pop_exec` closes its own (GF12). An `else`,
/// a `while` and an `update_exec` work on a selection, one that a write of
/// the counter `r0l` opened when no `if` did, so one is open after them.
pub(crate) fn selections(open: u32, ins: &Instr) -> u32 {
    let nest = ins.immediate("nest").unwrap_or(0) as u32;
    match ins.op {
        Op::IfIcmp | Op::IfFcmp => open + nest,
        Op::PopExec => open.saturating_sub(nest),
        Op::ElseIcmp | Op::ElseFcmp | Op::WhileIcmp | Op::WhileFcmp | Op::UpdateExec => open.max(1),
        _ => open,
    }
}

/// Whether the `stop` before `offset` of `code`, with `open` selections, is
/// inside control flow, so that the part goes on (GZ16b): the instruction
/// after it closes or flips a selection, and there is one to close (G82).
fn conditional_stop(code: &[u8], offset: usize, open: u32) -> bool {
    open > 0
        && matches!(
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
    let mut open = 0;
    while offset < code.len() {
        let ins =
            decode_one(code, offset).map_err(|source| ProgramError::Decode { part, source })?;
        offset += ins.len();
        open = selections(open, &ins);
        let stop = ins.op == Op::Stop && !conditional_stop(code, offset, open);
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
    RunDecoder::default().decode(code, part)
}

/// The most bytes [`decode_one`] looks at.
const WINDOW: usize = 16;

/// [`decode_run`] of code that is read a piece at a time (card #2998): a
/// refusal keeps the instructions decoded so far, and the next call, with
/// the same bytes and more after them, goes on behind them. The result is
/// that of [`decode_run`] on all the bytes: what is kept is what no byte
/// past the end of `code` could have changed.
#[derive(Debug, Default)]
pub struct RunDecoder {
    out: Vec<Instr>,
    offset: usize,
    open: u32,
    /// The code is a function's, which ends at its `ret`.
    function: bool,
}

impl RunDecoder {
    /// The decoder of a function (card #3483): instructions up to and
    /// including the `ret` that is under no selection.
    pub fn function() -> RunDecoder {
        RunDecoder {
            function: true,
            ..RunDecoder::default()
        }
    }

    /// Decode `code`, which starts with the bytes of the calls before.
    pub fn decode(&mut self, code: &[u8], part: &'static str) -> Result<Vec<Instr>, ProgramError> {
        // The last place whose instructions before it, and the look past a
        // `stop` among them, had a whole window of bytes.
        let mut sure = (self.out.len(), self.offset, self.open);
        let refusal = loop {
            if self.offset + WINDOW <= code.len() {
                sure = (self.out.len(), self.offset, self.open);
            }
            if self.offset >= code.len() {
                break ProgramError::NoStop { part };
            }
            let ins = match decode_one(code, self.offset) {
                Ok(ins) => ins,
                Err(source) => break ProgramError::Decode { part, source },
            };
            self.offset += ins.len();
            self.open = selections(self.open, &ins);
            let stop = ins.op == Op::Stop && !conditional_stop(code, self.offset, self.open);
            let returns = self.function && ins.op == Op::Ret && self.open == 0;
            self.out.push(ins);
            if stop && self.function {
                break ProgramError::NoReturn { part };
            }
            if stop || returns {
                return Ok(std::mem::take(&mut self.out));
            }
        };
        self.out.truncate(sure.0);
        (self.offset, self.open) = (sure.1, sure.2);
        Err(refusal)
    }

    /// After a decode that found the end: how many bytes of the code the
    /// result depends on. The look past the last `stop` reads bytes only
    /// where a selection is open.
    pub fn read(&self) -> usize {
        self.offset + if self.open > 0 { WINDOW } else { 0 }
    }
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

    /// G82 and G53 (card #2957): the bytes after the `stop` of a program in
    /// guest memory are no part of it, also when they look like the end of
    /// a selection. The words are Mesa's: `mov`, `stop`, then `pop_exec 1`
    /// and two bytes that are no instruction. Under an open `if` the same
    /// `stop` does not end the part, and the next one does.
    #[test]
    fn a_stop_with_no_selection_open_ends_the_part_whatever_follows() {
        let pop = "520e00000000";
        assert_eq!(decode_one(&hex(pop), 0).unwrap().op, Op::PopExec);
        let ops = |s: &str| -> Vec<Op> {
            let run = decode_run(&hex(s), "main").unwrap();
            run.iter().map(|i| i.op).collect()
        };
        let mov = "7e0184098000";
        assert_eq!(ops(&format!("{mov}8800{pop}ffff")), [Op::Mov, Op::Stop]);
        let open = "520800000000";
        let i = decode_one(&hex(open), 0).unwrap();
        assert_eq!((i.op, i.immediate("nest")), (Op::IfIcmp, Some(1)));
        assert_eq!(
            ops(&format!("{open}8800{pop}8800{pop}ffff")),
            [Op::IfIcmp, Op::Stop, Op::PopExec, Op::Stop]
        );
    }

    /// Card #2998: code read a piece at a time decodes as the whole does,
    /// wherever the pieces end, also between a `stop` under an open `if` and
    /// the `pop_exec` that says it goes on, and in code that is refused.
    #[test]
    fn a_run_read_in_pieces_is_the_run_of_the_whole() {
        let (mov, open, pop) = ("7e0184098000", "520800000000", "520e00000000");
        let long = format!("{mov}{open}{mov}8800{pop}{mov}0901000210fc0003");
        let good = hex(&format!("{}8800{mov}", long.repeat(3)));
        let mut bad = good.clone();
        bad[40] = 0xff;
        bad[41] = 0xff;
        for code in [&good, &bad] {
            for first in 0..=code.len() {
                for second in first..=code.len() {
                    let mut decoder = RunDecoder::default();
                    for end in [first, second, code.len()] {
                        let whole = decode_run(&code[..end], "main");
                        assert_eq!(
                            decoder.decode(&code[..end], "main"),
                            whole,
                            "{first} {second} {end}"
                        );
                        if whole.is_ok() {
                            // The bytes past those it names change nothing.
                            let read = decoder.read().min(end);
                            let mut other = code[..end].to_vec();
                            other[read..].fill(0xff);
                            assert_eq!(decode_run(&other, "main"), whole);
                            break;
                        }
                    }
                }
            }
        }
        assert!(decode_run(&good, "main").is_ok() && decode_run(&bad, "main").is_err());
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
