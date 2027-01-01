//! What of a preamble the host runs for each draw, ahead of its threads (card
//! #3851). A preamble is the same for every thread, and the general shader runs
//! it in each of them. The host gives the bits of the device only where a result
//! is exact, so the threads keep the rest, and what brings its registers.

use super::*;

/// The instructions of a preamble that the host runs, and those that the threads
/// run.
pub(super) struct Split {
    pub host: Vec<Instr>,
    pub threads: Vec<Instr>,
}

/// Whether [`run_preamble`] runs an instruction: its result is exact.
fn is_exact(ins: &Instr) -> bool {
    matches!(
        ins.op,
        Op::Mov
            | Op::Ldimm16
            | Op::Ldimm32
            | Op::Icsel
            | Op::And
            | Op::Andn1
            | Op::Andn2
            | Op::Or
            | Op::Xor
            | Op::Iadd
            | Op::Isub
            | Op::Imul
            | Op::Imadd
            | Op::Imsub
            | Op::Shr
            | Op::Shl
            | Op::Bfeil
            | Op::Extr
            | Op::U16ToF
            | Op::S16ToF
            | Op::U32ToF
            | Op::S32ToF
            | Op::Load
            | Op::UniformStore
    )
}

/// Whether an instruction that is not exact computes from its operands alone, or
/// is the key of a texture, which each thread keeps.
fn is_plain(ins: &Instr) -> bool {
    matches!(
        ins.op,
        Op::Fadd
            | Op::Fmul
            | Op::Ffma
            | Op::Hadd
            | Op::Hmul
            | Op::Hfma
            | Op::Fcsel
            | Op::Rcp
            | Op::Rsqrt
            | Op::Exp2
            | Op::Log2
            | Op::Floor
            | Op::Trunc
            | Op::TexStateStore
    )
}

fn uniforms(operands: &[Operand]) -> impl Iterator<Item = u16> + '_ {
    let of = operands.iter().filter(|o| o.kind == Kind::Uniform);
    of.flat_map(Operand::halves)
}

fn registers(operands: &[Operand]) -> impl Iterator<Item = u16> + '_ {
    let of = operands.iter().filter(|o| o.kind == Kind::Reg);
    of.flat_map(Operand::halves)
}

/// The two parts of `preamble`, each in its order. `None` where the threads have
/// to run all of it: it is not straight code of the instructions above, or the
/// order of two accesses to a uniform would be lost.
pub(super) fn split(preamble: &[Instr]) -> Option<Split> {
    let end = preamble.iter().position(|i| i.op == Op::Stop)?;
    let code: Vec<&Instr> = (preamble[..end].iter())
        .filter(|i| i.op != Op::Wait)
        .collect();
    if end + 1 != preamble.len() || code.is_empty() {
        return None;
    }
    // The instruction that last wrote each half, and whether the threads run it.
    let mut register: HashMap<u16, usize> = HashMap::new();
    let mut uniform: HashMap<u16, usize> = HashMap::new();
    let mut late = vec![false; code.len()];
    let mut from: Vec<Vec<usize>> = Vec::new();
    for (n, i) in code.iter().enumerate() {
        if !is_exact(i) && !is_plain(i) {
            return None;
        }
        from.push(
            registers(&i.srcs)
                .filter_map(|h| register.get(&h).copied())
                .collect(),
        );
        late[n] = !is_exact(i)
            || from[n].iter().any(|d| late[*d])
            || uniforms(&i.srcs).any(|h| uniform.get(&h).is_some_and(|d| late[*d]));
        register.extend(registers(&i.dests).map(|h| (h, n)));
        for h in uniforms(&i.dests) {
            if uniform.insert(h, n).is_some_and(|d| late[d] != late[n]) {
                return None;
            }
        }
    }
    let mut kept = late.clone();
    for n in (0..code.len()).rev().filter(|n| late[*n]) {
        let mut left = from[n].clone();
        while let Some(d) = left.pop() {
            if !std::mem::replace(&mut kept[d], true) {
                left.extend(&from[d]);
            }
        }
    }
    // The host is done before a thread starts: what a thread reads of the host is
    // the last that is written there.
    for (n, i) in code.iter().enumerate().filter(|(n, _)| kept[*n]) {
        let last = |h| uniform.get(&h).copied();
        if uniforms(&i.srcs).any(|h| last(h).is_some_and(|d| !late[d] && d > n)) {
            return None;
        }
        // It would write a uniform that the main part reads from the host.
        if !late[n] && uniforms(&i.dests).next().is_some() {
            return None;
        }
    }
    let of = |takes: &dyn Fn(usize) -> bool| -> Vec<Instr> {
        let taken = (0..code.len()).filter(|n| takes(*n));
        taken.map(|n| code[n].clone()).collect()
    };
    Some(Split {
        host: of(&|n| !late[n]),
        threads: of(&|n| kept[n]),
    })
}
