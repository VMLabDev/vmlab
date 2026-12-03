//! The lifters (DESIGN.md G3): one decoded instruction into the graph of its
//! block. One lifter per format and operation group: `integer.rs` for RV64I
//! arithmetic, M, Zba, Zbb and Zbs, `branch.rs` for the jumps and the
//! branches, `loadstore.rs` for the loads and stores of the flat address
//! space, `fp.rs` for F and D and the accesses of the FP CSRs.

mod branch;
pub mod builder;
mod fp;
mod integer;
mod loadstore;

pub use builder::{Builder, Next, RvExit, Stop};

use crate::decode::{Instruction, Mnemonic};

/// Whether a `fence` whose predecessor and successor sets are `sets`
/// (bits 27 to 20 of the instruction: PI, PO, PR, PW, SI, SO, SR, SW)
/// orders a store before a load.
pub fn orders_store_load(sets: u32) -> bool {
    sets >> 4 & 0b0001 != 0 && sets & 0b0010 != 0
}

/// Lift `insn`, whose bits are `raw`, at `builder.pc`. An instruction that
/// the core does not run in the graph ends the block with a stop.
pub fn lift(builder: &mut Builder, insn: &Instruction, raw: u32) {
    use Mnemonic::*;
    builder.len = insn.len;
    match insn.mnemonic {
        Illegal => builder.stop(Stop::Illegal(raw)),
        Ecall => builder.stop(Stop::Ecall),
        Ebreak => builder.stop(Stop::Ebreak),
        // A fence that orders earlier stores before later loads ends the
        // block, and the loop runs it as a full fence of the host (C10): an
        // x86 host keeps its own stores in a store buffer past later loads,
        // so the guest's half of a handshake with a device thread (the
        // event index of a virtio ring) needs it. The other fences, and the
        // pause hint, change nothing: the loop makes each access as one
        // call of the memory, in program order, and the host orders the
        // other pairs itself (G9).
        Fence if orders_store_load(insn.extra) => builder.stop(Stop::System(raw)),
        Fence | FenceTso | Pause => {}
        // The block ends, and the code stamps of the next block decide
        // whether a translation is still valid (G6).
        FenceI => {
            builder.jump_next();
        }
        Jal | Jalr | Beq | Bne | Blt | Bge | Bltu | Bgeu => branch::lift(builder, insn),
        Lb | Lh | Lw | Ld | Lbu | Lhu | Lwu | Sb | Sh | Sw | Sd => loadstore::lift(builder, insn),
        // `fflags`, `frm` and `fcsr` in the block; the other CSRs end it
        // (`Stop::System`).
        Csrrw | Csrrs | Csrrc | Csrrwi | Csrrsi | Csrrci if matches!(insn.extra, 1..=3) => {
            fp::csr(builder, insn, raw)
        }
        // A read of `time` where the context of the block allows it: a
        // helper call, not a block end (G7c). A write, or a read that the
        // counter-enable bits refuse, ends the block below.
        Csrrs | Csrrc | Csrrsi | Csrrci
            if insn.extra == u32::from(crate::csr::number::TIME)
                && builder.time.is_some()
                && match insn.mnemonic {
                    Csrrs | Csrrc => insn.rs1 == 0,
                    _ => insn.imm & 0x1f == 0,
                } =>
        {
            let clock = builder.constant(builder.time.unwrap_or(0));
            // The distance from the entry, not the PC: it only keeps two
            // reads apart (`helpers::TIME`), and the block holds no PC.
            let pc = builder.distance(0);
            let value = builder.call(
                vmlab_hv_tcg_ir::native::ScalarType::Bits(64),
                &crate::helpers::TIME,
                &[clock, pc],
            );
            builder.set_x(insn.rd, value);
        }
        m if m.is_fp() => fp::lift(builder, insn, raw),
        m if m.format() == crate::decode::Format::Atomic => builder.stop(Stop::Atomic(raw)),
        m if m.is_integer() => integer::lift(builder, insn),
        _ => builder.stop(Stop::System(raw)),
    }
}
