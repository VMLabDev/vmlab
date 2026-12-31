//! The lifters of the system instructions (card C6): exception generation,
//! `ERET`, `MRS` and `MSR`, the PSTATE forms, the hint space and the
//! barriers.
//!
//! Most of them end their block with a `Trap`, which the loop runs in Rust
//! after the registers are written back (DESIGN.md G3d): they can take an
//! exception, change the level or write a system register. What stays in
//! the graph is what a guest runs often and what touches only register
//! slots: the hints, the barriers, and NZCV, FPCR and FPSR. An `MRS` of a
//! register that is a stored word, such as TPIDR_EL1, stays in the block
//! too, as an ordered helper call (R10) that compiled code makes a load of
//! (`crate::stored`, card #3123), and so does `MSR DAIFSet` above EL0.
//!
//! Sources read (DESIGN.md "Sources"):
//! - S1: the generated tables, for the records, their fields and the PSTATE
//!   field encodings, and LLVM's names of the barrier options and of `SSBB`
//!   and `PSSBB` (card #1522).
//! - S6: the lockstep against QEMU and the probe of its system registers
//!   (`tests/qemu-cortex-a53-sysregs.txt`).
//! - No file of S2 to S5 was opened, and no text of the Arm manual. QEMU's
//!   source was not read (X1).

use super::Lifted;
use super::builder::{Builder, Flags, PstateField, Trap};
use crate::asked::DC_ZVA;
use crate::exception::Exception;
use crate::generated::decode::{
    CRmSystemI, ExceptionGeneration, HintI, MRSI, MSRI, MSRpstateImm0_15, Record, UDFType,
};
use crate::state::slot;
use crate::stored::{self, Source};
use crate::sysreg::{self, FPSR_MASK};
use vmlab_hv_tcg_ir::native::Binary;

/// The encodings of the three registers that are register slots.
const NZCV: u32 = 0xda10;
const FPCR: u32 = 0xda20;
const FPSR: u32 = 0xda21;

pub(super) fn trap(b: &mut Builder, trap: Trap) -> Lifted {
    b.trap(trap);
    Lifted::Branch
}

/// The instruction takes the Undefined Instruction exception on this CPU.
pub fn undefined(b: &mut Builder) -> Lifted {
    trap(b, Trap::Exception(Exception::Undefined))
}

/// `SVC`, `HVC`, `BRK`, `HLT`, `DCPS1` and `DCPS2`. `HLT` and the `DCPS`
/// forms belong to halting debug, which this CPU does not have.
pub fn exception(b: &mut Builder, record: Record, f: &ExceptionGeneration) -> Lifted {
    let immediate = f.imm as u16;
    match record {
        Record::SVC => trap(b, Trap::Exception(Exception::SupervisorCall(immediate))),
        Record::HVC => trap(b, Trap::Hvc(immediate)),
        Record::BRK => trap(b, Trap::Exception(Exception::Breakpoint(immediate))),
        Record::HLT | Record::DCPS1 | Record::DCPS2 => undefined(b),
        _ => Lifted::Unsupported,
    }
}

/// `UDF`: permanently undefined.
pub fn udf(b: &mut Builder, _record: Record, _f: &UDFType) -> Lifted {
    undefined(b)
}

/// `ERET`, and `DRPS`, which is undefined outside debug state.
pub fn special_return(b: &mut Builder, record: Record) -> Lifted {
    match record {
        Record::ERET => trap(b, Trap::Eret),
        Record::DRPS => undefined(b),
        _ => Lifted::Unsupported,
    }
}

/// The hint space. On this CPU every hint is a NOP but `WFI`, `WFE`, `SEV`
/// and `SEVL`, which the loop runs: `WFE` waits for an event of the event
/// register (card #1607), which `SEV` sets on every CPU and `SEVL` on its
/// own. SCTLR_EL1 traps `WFE` at EL0, and HCR_EL2.TWE in a guest (E9 of
/// phase asahi).
pub fn hint(b: &mut Builder, _record: Record, f: &HintI) -> Lifted {
    match f.imm & 0x7f {
        2 => trap(b, Trap::Wfe),
        3 => trap(b, Trap::Wfi),
        4 => trap(b, Trap::Sev { local: false }),
        5 => trap(b, Trap::Sev { local: true }),
        _ => Lifted::Next,
    }
}

/// The hints that have a record of their own: `NOP`, the pointer
/// authentication hints, `CHKFEAT`. All are NOPs on this CPU, but the PAC
/// hints on a model with pointer authentication (card Y13).
pub fn no_operands(b: &mut Builder, record: Record) -> Lifted {
    super::pauth::hint(b, record).unwrap_or(Lifted::Next)
}

/// The two records of `SimpleSystemI`: `CFINV` of FlagM, and `SB`, the
/// speculation barrier of Armv8.5 (L9 of phase-aarch64-v8x). This core
/// does not speculate, so `SB` does what `ISB` does here: nothing, and the
/// block goes on.
pub fn simple(b: &mut Builder, record: Record) -> Lifted {
    match record {
        Record::CFINV => super::flagm::cfinv(b),
        Record::SB => Lifted::Next,
        _ => Lifted::Unsupported,
    }
}

/// `CLREX`, `DSB`, `DMB` and `ISB`. `CLREX` ends the exclusive mark of the
/// CPU, which the loop holds. `ISB` does nothing: the core has no pipeline
/// to flush, and the code stamps keep the translations current.
///
/// A `DMB` or a `DSB` that orders earlier stores before later loads is an
/// ordered call of `FULL_FENCE`, which runs a full fence of the host, in
/// the interpreter and in compiled code alike (card #1522). Every access
/// of a block is one host access in program order, and an x86 host keeps
/// the order of every pair but one: a store waits in the store buffer while
/// a later load of another address goes ahead. The other barriers stay
/// free.
pub fn barrier(b: &mut Builder, record: Record, f: &CRmSystemI) -> Lifted {
    match record {
        Record::CLREX => trap(b, Trap::ClearExclusive),
        Record::DMB | Record::DSB if orders_store_load(record, f.crm) => {
            b.call_ordered(64, &FULL_FENCE, &[]);
            Lifted::Next
        }
        _ => Lifted::Next,
    }
}

/// Whether the `DMB` or `DSB` of `crm` orders a store before a later load.
/// The names of S1's barrier options give the two fields: CRm<1:0> is the
/// kind (1 `LD`, 2 `ST`, 3 both, as in `ishld`, `ishst`, `ish`) and CRm<3:2>
/// the domain (0 `OSH`, 1 `NSH`, 2 `ISH`, 3 the full system, `SY`). A
/// load-only kind orders no store before a load, and for the kind of both
/// the non-shareable domain is taken as this CPU alone, which program order
/// serves.
///
/// The store-only kind differs between the two (card #3410; the sections are
/// of the Arm Architecture Reference Manual, DDI 0487 issue N.a). `DMB ST`
/// orders a store before later stores only (B2.3.7, "Barrier-ordered-before"),
/// which an x86 host does by itself, so it stays free. `DSB ST` orders it
/// before every later access, loads too (B2.3.7, "DSB-ordered-before"), as no
/// later instruction does any part of its work until the `DSB` completes
/// (B2.6.9). `OSHST`, `NSHST` and `ISHST` behave as `ST` (C6.2.152), so the
/// domain does not count.
///
/// `DSB #0` and `DSB #4` are `SSBB` and `PSSBB` in S1, barriers of
/// speculation that this core, which does not speculate, need not fence.
/// The other options of kind 0 have no name in S1: they take the fence,
/// which costs time and never a wrong order.
pub fn orders_store_load(record: Record, crm: u32) -> bool {
    let (domain, kind) = (crm >> 2 & 3, crm & 3);
    match (record, kind) {
        (Record::DSB, 0) => domain >= 2,
        (Record::DMB, 0) => true,
        (Record::DSB, 2) => true,
        (Record::DMB | Record::DSB, 3) => domain != 1,
        _ => false,
    }
}

fn full_fence(_context: &mut dyn std::any::Any, _args: &[u128], results: &mut [u128]) {
    std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
    results.fill(0);
}

/// A full fence of the host (`mfence` on x86): no later access of this CPU
/// goes ahead of an earlier one. Its result is zero and unused.
pub static FULL_FENCE: vmlab_hv_tcg_ir::native::Helper = vmlab_hv_tcg_ir::native::Helper {
    name: "a64_full_fence",
    args: 0,
    results: 1,
    effects: vmlab_hv_tcg_ir::native::Effects::READS_MEMORY
        .union(vmlab_hv_tcg_ir::native::Effects::WRITES_MEMORY),
    function: vmlab_hv_tcg_ir::native::HelperFn::Ordered(full_fence),
};

/// `MRS`. NZCV, FPCR and FPSR are register slots and stay in the graph.
pub fn mrs(b: &mut Builder, _record: Record, f: &MRSI) -> Lifted {
    let fp = b.context().fp;
    match f.systemreg {
        NZCV => {
            let flags = b.nzcv();
            let flags = b.zero_extend(flags, 64);
            let value = b.shl(64, flags, 28);
            b.set_x(f.rt, 64, value);
            Lifted::Next
        }
        FPCR | FPSR if !fp => trap(b, Trap::Exception(Exception::FpAccess)),
        FPCR | FPSR => {
            let value = b.read(if f.systemreg == FPCR {
                slot::FPCR
            } else {
                slot::FPSR
            });
            let value = b.zero_extend(value, 64);
            b.set_x(f.rt, 64, value);
            Lifted::Next
        }
        encoding => {
            // A word of the state that this level may read without a
            // condition outside the context is read inside the block. A write
            // of a system register ends its block, or is made at its place of
            // the block, so the word is current.
            if let Some(source) = stored::source(encoding as u16, b.context()) {
                let value = match source {
                    Source::Word(word) => {
                        let word = b.imm(64, word.id());
                        b.call_ordered(64, &stored::READ_WORD, &[word])
                    }
                    Source::Slot(slot) => b.read(slot),
                    Source::Constant(value) => b.imm(64, value),
                };
                b.set_x(f.rt, 64, value);
                return Lifted::Next;
            }
            trap(
                b,
                Trap::Mrs {
                    encoding: encoding as u16,
                    rt: f.rt as u8,
                },
            )
        }
    }
}

/// `MSR` of a register. The PSTATE forms `MSR SSBS, #imm` and `MSR DIT,
/// #imm` arrive here too: LLVM's PSTATE table gives them features that are
/// no set of the decoder, so its `MSRpstateImm4` refuses them and the word
/// falls through to this record (op0 0, CRn 4, Rt 31, the immediate in
/// CRm). The loop refuses them on a model without the field.
pub fn msr(b: &mut Builder, _record: Record, f: &MSRI) -> Lifted {
    let fp = b.context().fp;
    let (op0, op1, crn, crm, op2) = (
        f.systemreg >> 14,
        (f.systemreg >> 11) & 7,
        (f.systemreg >> 7) & 15,
        (f.systemreg >> 3) & 15,
        f.systemreg & 7,
    );
    if op0 == 0 && crn == 4 && f.rt == 31 && op1 == 3 && matches!(op2, 1 | 2) {
        let field = if op2 == 1 {
            PstateField::Ssbs
        } else {
            PstateField::Dit
        };
        return trap(
            b,
            Trap::MsrPstate {
                field,
                immediate: crm as u8,
            },
        );
    }
    match f.systemreg {
        NZCV => {
            let value = b.x(f.rt, 64);
            let flags = b.slice(value, 28, 4);
            b.set_flags(Flags::Explicit(flags));
            Lifted::Next
        }
        FPCR | FPSR if !fp => trap(b, Trap::Exception(Exception::FpAccess)),
        // `MSR <field>, #imm` of a PSTATE field that LLVM's decoder gives to
        // a feature that the decoder does not select (op0 0, CRn 4, Rt 31):
        // PAN and UAO (N1, N6). The field is op1:op2 and the value CRm<0>.
        // The loop runs it for a CPU model that has the field, and takes
        // any other as undefined.
        encoding if encoding >> 14 == 0 && (encoding >> 7) & 15 == 4 && f.rt == 31 => {
            let field = match (encoding >> 11 & 7) << 3 | (encoding & 7) {
                0b000_100 => PstateField::Pan,
                0b000_011 => PstateField::Uao,
                _ => return undefined(b),
            };
            trap(
                b,
                Trap::MsrPstate {
                    field,
                    immediate: (encoding >> 3) as u8 & 15,
                },
            )
        }
        FPCR | FPSR => {
            let (slot, mask) = if f.systemreg == FPCR {
                (slot::FPCR, sysreg::fpcr_mask(b.features()))
            } else {
                (slot::FPSR, FPSR_MASK)
            };
            let value = b.x(f.rt, 32);
            let mask = b.imm(32, mask);
            let value = b.binary(32, Binary::And, value, mask);
            b.write(slot, value);
            // The helpers of later instructions take FPCR from the slot, so
            // the block can go on.
            Lifted::Next
        }
        encoding if let Some((target, mask)) = stored::target(encoding as u16, b.context()) => {
            let value = b.x(f.rt, 64);
            match target {
                Source::Slot(slot) => b.write(slot, value),
                Source::Word(word) => {
                    let id = b.imm(64, word.id());
                    // The bits that no write changes stay.
                    let value = if mask == u64::MAX {
                        value
                    } else {
                        let old = b.call_ordered(64, &stored::READ_WORD, &[id]);
                        let (keep, mask) = (b.imm(64, !mask), b.imm(64, mask));
                        let old = b.binary(64, Binary::And, old, keep);
                        let value = b.binary(64, Binary::And, value, mask);
                        b.binary(64, Binary::Or, old, value)
                    };
                    b.call_ordered(64, &stored::WRITE_WORD, &[id, value]);
                }
                Source::Constant(_) => return undefined(b),
            }
            Lifted::Next
        }
        _ => trap(
            b,
            Trap::Msr {
                encoding: f.systemreg as u16,
                rt: f.rt as u8,
            },
        ),
    }
}

/// `SYS` and `SYSL`: the cache, TLB and address translation operations
/// (card C8). The loop runs each: it can fault, trap, write memory or drop
/// translations. But `DC ZVA` is a store of the block where the context
/// lets it run (`Context::zva`, card #3123).
pub fn sys(b: &mut Builder, op1: u32, cn: u32, cm: u32, op2: u32, rt: u32, read: bool) -> Lifted {
    let encoding = (op1 << 11 | cn << 7 | cm << 3 | op2) as u16;
    if encoding == DC_ZVA && !read && b.context().zva {
        let address = b.x(rt, 64);
        b.zero_block(address);
        return Lifted::Next;
    }
    trap(
        b,
        Trap::Sys {
            encoding,
            rt: rt as u8,
            read,
        },
    )
}

/// `MSR` of a PSTATE field with an immediate: `SPSel`, `DAIFSet` and
/// `DAIFClr` in the 3d set, and `SSBS` and `DIT` (phase-aarch64-v8x N9,
/// N13), which the loop refuses on a model without them. The field is
/// op1:op2.
pub fn msr_pstate(b: &mut Builder, _record: Record, f: &MSRpstateImm0_15) -> Lifted {
    let field = match f.pstatefield {
        // Above EL0 nothing traps it. The block ends, and its end goes on
        // to the block of the other context (card #3123).
        0b000_101 if b.context().el != 0 => {
            b.select_sp(f.imm & 1 != 0);
            return Lifted::Branch;
        }
        0b000_101 => PstateField::SpSel,
        0b011_001 => PstateField::Ssbs,
        0b011_010 => PstateField::Dit,
        // Above EL0 nothing traps it, and it makes no interrupt due: the
        // block goes on (card #3123). At EL0 it asks SCTLR.UMA.
        0b011_110 if b.context().el != 0 => {
            let bits = b.imm(64, u64::from(f.imm) & 15);
            b.call_ordered(64, &stored::MASK_INTERRUPTS, &[bits]);
            return Lifted::Next;
        }
        0b011_110 => PstateField::DaifSet,
        0b011_111 => PstateField::DaifClr,
        _ => return undefined(b),
    };
    trap(
        b,
        Trap::MsrPstate {
            field,
            immediate: f.imm as u8 & 15,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_barriers_that_order_a_store_before_a_load_fence_the_host() {
        // CRm: OSH 0x3, NSH 0x7, ISH 0xb, SY 0xf; LD and ST below each.
        let fenced = |record| {
            (0..16)
                .filter(|crm| orders_store_load(record, *crm))
                .collect::<Vec<_>>()
        };
        assert_eq!(fenced(Record::DMB), [0x0, 0x3, 0x4, 0x8, 0xb, 0xc, 0xf]);
        // Every store-only `DSB` (0x2, 0x6, 0xa, 0xe) and no store-only `DMB`.
        assert_eq!(
            fenced(Record::DSB),
            [0x2, 0x3, 0x6, 0x8, 0xa, 0xb, 0xc, 0xe, 0xf]
        );
        assert!(!orders_store_load(Record::ISB, 0xf));
        assert!(!orders_store_load(Record::CLREX, 0xf));
    }
}
