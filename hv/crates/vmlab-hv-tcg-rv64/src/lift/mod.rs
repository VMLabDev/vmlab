//! The lifters (DESIGN.md G3): one decoded instruction into the graph of its
//! block. One lifter per format and operation group: `integer.rs` for RV64I
//! arithmetic, M, Zba, Zbb and Zbs, `branch.rs` for the jumps and the
//! branches, `loadstore.rs` for the loads and stores of the flat address
//! space, `fp.rs` for F and D and the accesses of the FP CSRs, `atomic.rs`
//! for the instructions of A (phase 3c C2).

pub mod atomic;
mod branch;
pub mod builder;
mod fp;
mod integer;
mod loadstore;

pub use builder::{Builder, Next, RvExit, Stop};

use crate::csr::number;
use crate::decode::{Instruction, Mnemonic};
use crate::state::Privilege;

/// Whether a `fence` whose predecessor and successor sets are `sets`
/// (bits 27 to 20 of the instruction: PI, PO, PR, PW, SI, SO, SR, SW)
/// orders a store before a load.
pub fn orders_store_load(sets: u32) -> bool {
    sets >> 4 & 0b0001 != 0 && sets & 0b0010 != 0
}

/// How a block reads the CSR `csr` in place of a stop (phase 3c C2, H1c):
/// the CSRs that a boot reads most (C1's counts), none of which an
/// instruction inside a block changes, where `privilege` may read them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CsrInBlock {
    /// From the `mstatus` slot of the block, which an FP instruction of the
    /// same block may have made dirty: `sstatus` and `mstatus`.
    Status(u64),
    /// From the state of the hart (`helpers::CSR_READ`).
    State,
}

/// Whether a read of `csr` at `privilege` is made inside its block, and how.
pub fn csr_in_block(csr: u16, privilege: Privilege) -> Option<CsrInBlock> {
    use number::*;
    // The lowest privilege of a CSR is bits 9 and 8 of its number.
    if (privilege as u16) < (csr >> 8 & 3) {
        return None;
    }
    match csr {
        SSTATUS => Some(CsrInBlock::Status(crate::csr::mstatus::SSTATUS)),
        MSTATUS => Some(CsrInBlock::Status(u64::MAX)),
        SSCRATCH | SEPC | SCAUSE | STVAL | MSCRATCH | MEPC | MCAUSE | MTVAL => {
            Some(CsrInBlock::State)
        }
        _ => None,
    }
}

/// Whether the CSR instruction `insn` only reads its CSR: `csrrs` and
/// `csrrc` of `x0`, and their immediate forms with 0.
fn reads_only(insn: &Instruction) -> bool {
    match insn.mnemonic {
        Mnemonic::Csrrs | Mnemonic::Csrrc => insn.rs1 == 0,
        Mnemonic::Csrrsi | Mnemonic::Csrrci => insn.imm & 0x1f == 0,
        _ => false,
    }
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
        // A fence that orders earlier stores before later loads is a full
        // fence of the host inside the block (C10, phase 3c C2 H1b): an x86
        // host keeps its own stores in a store buffer past later loads, so
        // the guest's half of a handshake with a device thread (the event
        // index of a virtio ring) needs it. The other fences, and the pause
        // hint, change nothing: the block makes each access as one call of
        // the memory, in program order, and the host orders the other pairs
        // itself (G9).
        Fence if orders_store_load(insn.extra) => {
            builder.ordered(&crate::helpers::FENCE, &[]);
        }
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
        // The reads of the CSRs that a boot reads most, inside the block
        // (phase 3c C2, H1c). The other accesses, and every write, end it.
        Csrrs | Csrrc | Csrrsi | Csrrci if reads_only(insn) => {
            match csr_in_block(insn.extra as u16, builder.privilege) {
                Some(CsrInBlock::Status(mask)) => {
                    let status = builder.mstatus();
                    let mask = builder.constant(mask);
                    let value = builder.bin(vmlab_hv_tcg_ir::native::Binary::And, status, mask);
                    builder.set_x(insn.rd, value);
                }
                Some(CsrInBlock::State) => {
                    let csr = builder.constant(u64::from(insn.extra));
                    let value = builder.ordered(&crate::helpers::CSR_READ, &[csr]);
                    if let Some(value) = value {
                        builder.set_x(insn.rd, value);
                    }
                }
                None => builder.stop(Stop::System(raw)),
            }
        }
        m if m.is_fp() => fp::lift(builder, insn, raw),
        m if m.format() == crate::decode::Format::Atomic => atomic::lift(builder, insn),
        m if m.is_integer() => integer::lift(builder, insn),
        _ => builder.stop(Stop::System(raw)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_csr_read_stays_in_its_block_only_where_its_privilege_may_read_it() {
        use Privilege::*;
        assert_eq!(
            csr_in_block(number::SSTATUS, Supervisor),
            Some(CsrInBlock::Status(crate::csr::mstatus::SSTATUS))
        );
        assert_eq!(
            csr_in_block(number::MSTATUS, Machine),
            Some(CsrInBlock::Status(u64::MAX))
        );
        assert_eq!(
            csr_in_block(number::SSCRATCH, Machine),
            Some(CsrInBlock::State)
        );
        // Below the privilege of the CSR: the stop, and its trap.
        assert_eq!(csr_in_block(number::SSTATUS, User), None);
        assert_eq!(csr_in_block(number::MSCRATCH, Supervisor), None);
        // A CSR outside the list.
        assert_eq!(csr_in_block(number::SATP, Supervisor), None);
        assert_eq!(csr_in_block(number::MIP, Machine), None);
    }
}
