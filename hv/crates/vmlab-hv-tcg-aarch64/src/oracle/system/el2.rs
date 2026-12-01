//! The group `el2` of the instruction lockstep (card Z4 of phase asahi, E8
//! of `hv/docs/plans/phase-asahi/DESIGN.md`): the streams of the group
//! `system`, run at EL2 with HCR_EL2.E2H and TGE set, against QEMU's `max`
//! on `virt,virtualization=on`. The image sets E2H and TGE first and never
//! clears E2H, because the leader allows that and our model does not (E1).
//! So the EL1 names of the vector table and of the streams reach the
//! registers of EL2, `_EL12` and `_EL02` reach those of EL1 and EL0, the
//! exceptions of EL0 go to EL2, and an `ERET` goes to EL0, to EL2, or to a
//! state that EL2 cannot return to (EL1 under TGE among them).
//!
//! What the streams leave out: the trap bits of HCR_EL2, MDCR_EL2 and
//! CPTR_EL2 beyond FPEN, which act on a guest at EL1 that these streams
//! never run (the group `el2-s2` of card Z20 runs one: `translate.rs`); the
//! registers that QEMU has at EL2 and our model does not (`agreed`).
//!
//! QEMU is a black box here: its register values and exceptions.

use super::{safe_value as el1_safe_value, spsr as el1_spsr};
use crate::oracle::asm;
use crate::oracle::stream::Rng;
use crate::oracle::{Compared, compared as el1_compared};
use crate::sysreg::{self, Extensions, Kind, ROWS, Rw, Special};

/// CPSR of the state that every round of the group starts from, without
/// the flags: EL2 with SP_EL2, and D, A, I and F set. QEMU's `virt` with
/// `virtualization=on` resets to it.
pub const CPSR_EL2H: u32 = 0x3c9;

/// HCR_EL2 of every round: E2H, TGE and RW.
pub const HOST: u64 = sysreg::HCR_E2H | sysreg::HCR_TGE | sysreg::HCR_RW;

/// The machine of QEMU for the group.
pub const MACHINE: &str = "virt,virtualization=on";

/// The first words of every image: HCR_EL2 takes `HOST`.
pub fn prelude() -> Vec<u32> {
    let mut words = asm::load(16, HOST).to_vec();
    words.push(asm::msr(ROWS[sysreg::reg::HCR_EL2].encoding, 16));
    words.push(0xd503_3fdf); // isb
    words
}

/// Whether a stream at EL2 can name the encoding: outside the spaces of
/// EL2 and EL3 (op1 4 to 6) as the group `system` decides, and inside them
/// only a register that our table has. QEMU's `max` has registers of EL2
/// that our model leaves out (the fine-grained traps, nested
/// virtualization, MPAM, the virtual GIC interface).
pub fn agreed(encoding: u16) -> bool {
    let op1 = (encoding >> 11) & 7;
    if !(4..=6).contains(&op1) {
        return true;
    }
    match sysreg::find(encoding) {
        // No GICv3 on the leader's machine: its ICH_ registers are
        // undefined there.
        Some(row) => !matches!(ROWS[row].kind, Kind::Absent(_)) && ROWS[row].name != "ICH_HCR_EL2",
        None => false,
    }
}

/// The registers that a round of the group compares: those of the group
/// `system`, which at EL2 are the registers of EL1 that `_EL12` reaches,
/// and every register of EL2 that a write changes, with the timers of EL2.
pub fn compared() -> Vec<Compared> {
    let mut list = el1_compared();
    for (at, row) in ROWS.iter().enumerate() {
        // A row of a model with more than EL2 (the GICv3 virtual CPU
        // interface of `apple-m1`) is no register of `vmlab-v8.5-el2`.
        if !row.needs.contains(Extensions::EL2)
            || !sysreg::V8_5_EL2.extensions.contains(row.needs)
            || row.el2 != Rw::Rw
        {
            continue;
        }
        let stored = row.kind == Kind::Stored && row.mask != 0;
        let timer = matches!(
            row.kind,
            Kind::Special(Special::TimerCompare(_) | Special::TimerControl(_))
        );
        if stored || timer {
            list.push(Compared {
                qemu: row.name,
                row: Some(at),
            });
        }
    }
    list
}

/// A saved PSTATE for a return from EL2: mostly EL0, some EL2, some EL1,
/// which EL2 cannot return to under TGE, and some that no level can. Never
/// AArch32: QEMU 11.1.3 stops on an assertion
/// (`get_a32_user_mem_index: code should not be reached`) when such a
/// return from EL2 under E2H and TGE goes on into A32 code.
pub fn spsr(rng: &mut Rng) -> u64 {
    let saved = match rng.below(10) {
        0..=1 => {
            let flags = rng.below(16) << 28 | rng.below(16) << 6;
            let il = u64::from(rng.chance(1, 10)) << 20;
            flags | il | [0b01000, 0b01001][rng.below(2) as usize]
        }
        _ => el1_spsr(rng),
    };
    saved & !AARCH32
}

/// SPSR.M[4]: the saved state is AArch32.
pub const AARCH32: u64 = 0x10;

/// Where the vector table of a stream at EL2 holds the routine that writes
/// SPSR_EL2 from X16 without its AArch32 bit, and returns: in the free
/// words of its last entry, which no exception and no branch of the stream
/// reaches. QEMU 11.1.3 stops when a return goes on into A32 code (`spsr`),
/// and a branch of a stream can land on any word, also on an `MSR` whose
/// register holds a value that no `AND` cleaned. A stream writes SPSR_EL2
/// by a call of this routine only.
pub const TRAMPOLINE: u64 = 0x7e0;

/// Put the routine of `TRAMPOLINE` into a vector table.
pub fn add_trampoline(table: &mut [u32]) {
    let at = (TRAMPOLINE / 4) as usize;
    let routine = [
        // and x16, x16, #!0x10: 63 ones rotated right by 59.
        0x9240_0000 | 59 << 16 | 62 << 10 | 16 << 5 | 16,
        asm::msr(ROWS[sysreg::reg::SPSR_EL2].encoding, 16),
        0xd65f_03c0, // ret
    ];
    assert!(
        table[at..at + routine.len()]
            .iter()
            .all(|word| *word == asm::NOP),
        "the words of the routine are free"
    );
    table[at..at + routine.len()].copy_from_slice(&routine);
}

/// A value for a write at EL2 by the name of `row`, inside what the
/// lockstep follows. `None`: the stream does not write the register.
pub fn safe_value(row: usize, rng: &mut Rng, table: u64, image: (u64, u64)) -> Option<u64> {
    let target = sysreg::redirect_at(row, 2);
    let any = match rng.below(8) {
        0 => 0,
        1 => u64::MAX,
        2 => rng.below(16),
        _ => rng.next_u64(),
    };
    Some(match ROWS[target].name {
        "HCR_EL2" => HOST,
        "SCTLR_EL2" => any & !1,
        "TCR_EL2" => any & !(3 << 37),
        "VBAR_EL2" => table | (any & 0x1f),
        "SPSR_EL2" => spsr(rng),
        "ELR_EL2" if rng.chance(9, 10) => image.0 + 4 * rng.below(image.1 / 4),
        "CNTHV_CVAL_EL2" | "CNTHP_CVAL_EL2" => {
            if rng.chance(1, 2) {
                any & 0xffff
            } else {
                any | 1 << 63
            }
        }
        "CNTHV_TVAL_EL2" | "CNTHP_TVAL_EL2" | "MDCR_EL2" => return None,
        "CPTR_EL2" => any & (3 << 20),
        "CNTHCTL_EL2" => any & 0x3ff,
        _ if ROWS[target].needs.contains(Extensions::EL2) => any,
        _ => return el1_safe_value(target, rng, table, image),
    })
}

/// Whether a write of the register takes its value from the stream, never
/// from what a register holds.
pub fn hazard(row: usize) -> bool {
    matches!(
        ROWS[row].name,
        "HCR_EL2"
            | "SCTLR_EL2"
            | "TCR_EL2"
            | "VBAR_EL2"
            | "SPSR_EL2"
            | "ELR_EL2"
            | "CNTHV_CVAL_EL2"
            | "CNTHP_CVAL_EL2"
            | "CPTR_EL2"
            | "CNTHCTL_EL2"
    )
}

/// Why a write of `value` to the register of `row` at EL2 takes a round
/// out of what the lockstep follows, beyond `system::unfollowed`.
pub fn unfollowed(row: usize, value: u64) -> Option<&'static str> {
    match ROWS[row].name {
        // HOST; E2H and RW, and stage 2 with the traps of a hypervisor for
        // a guest at EL1 (the group `el2-s2`, card Z20 of phase asahi, E9).
        "HCR_EL2"
            if value | sysreg::HCR_E2H != HOST
                && value | sysreg::HCR_E2H != sysreg::HCR_E2H | sysreg::HCR_RW
                && (value & sysreg::HCR_TGE != 0
                    || value & sysreg::HCR_VM == 0
                    || value & sysreg::HCR_RW == 0) =>
        {
            Some("HCR_EL2 other than E2H, TGE and RW, and no guest under stage 2")
        }
        "CPTR_EL2" if value & !(3 << 20) != 0 => Some("a trap of CPTR_EL2 beyond FPEN (E9)"),
        "MDCR_EL2" if value != 0 => Some("a trap of MDCR_EL2 (E9)"),
        "CNTHCTL_EL2" if value & !0xfff != 0 => {
            Some("a bit of CNTHCTL_EL2 that the model does not have")
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exception::{Cause, Exception};
    use crate::exec::{Cpu, Stop};
    use crate::oracle::follow::ROUND_COUNT;
    use crate::oracle::stream::Generator;
    use crate::oracle::system::TABLE_BYTES;
    use crate::state::State;
    use crate::timer::Clock;
    use vmlab_hv_tcg::FlatMemory;

    const BASE: u64 = 0x4200_0000;

    #[test]
    fn the_values_of_a_stream_at_el2_stay_inside_what_the_lockstep_follows() {
        let mut rng = Rng(3);
        let image = (BASE + 0x900, 0x400);
        let value = |name: &str, rng: &mut Rng| safe_value(sysreg::index(name), rng, BASE, image);
        for _ in 0..1000 {
            assert_eq!(value("HCR_EL2", &mut rng), Some(HOST));
            // The EL1 name reaches SCTLR_EL2: no MMU there either.
            assert_eq!(value("SCTLR_EL1", &mut rng).unwrap() & 1, 0);
            assert_eq!(value("VBAR_EL1", &mut rng).unwrap() & !0x1f, BASE);
            assert_eq!(value("CPACR_EL1", &mut rng).unwrap() & !(3 << 20), 0);
            assert_eq!(value("MDCR_EL2", &mut rng), None);
            assert_eq!(value("CNTP_TVAL_EL0", &mut rng), None);
        }
        for _ in 0..4000 {
            assert_eq!(spsr(&mut rng) & AARCH32, 0);
        }
        let mut table = super::super::vector_table(0x3c9);
        add_trampoline(&mut table);
        let and = table[(TRAMPOLINE / 4) as usize];
        let field = crate::field(crate::Record::ANDXri, "imm", and).unwrap();
        assert_eq!(crate::fields::logical_immediate(field, 64), Some(!AARCH32));
        let mut generator = Generator::new(9);
        generator.lead = crate::oracle::lead::Lead::Max;
        generator.el2 = true;
        let words = generator.system_image(BASE, 4000);
        let direct = |name: &str| asm::msr(ROWS[sysreg::index(name)].encoding, 0) & !31;
        let writes = words[0x800 / 4..]
            .iter()
            .filter(|word| **word & !31 == direct("SPSR_EL2") || **word & !31 == direct("SPSR_EL1"))
            .count();
        assert_eq!(writes, 0);
        assert!(unfollowed(sysreg::reg::HCR_EL2, 0).is_some());
        assert!(unfollowed(sysreg::reg::HCR_EL2, HOST).is_none());
        assert!(unfollowed(sysreg::reg::CPTR_EL2, 1 << 28).is_some());
        assert!(agreed(ROWS[sysreg::reg::HCR_EL2].encoding));
        assert!(agreed(ROWS[sysreg::index("TCR_EL12")].encoding));
        // HFGRTR_EL2, which the leader has and the model does not.
        assert!(!agreed(sysreg::encoding(3, 4, 1, 1, 4)));
        assert!(!agreed(ROWS[sysreg::index("ICH_HCR_EL2")].encoding));
        let names: Vec<&str> = compared().iter().map(|register| register.qemu).collect();
        for name in [
            "HCR_EL2",
            "SCTLR_EL2",
            "SPSR_EL2",
            "CNTHV_CVAL_EL2",
            "SCTLR_EL1",
        ] {
            assert!(names.contains(&name), "{name}");
        }
        assert!(!names.contains(&"SCTLR_EL12"));
    }

    /// Run streams of the group on our interpreter alone, at EL2.
    #[test]
    fn a_stream_at_el2_runs_through_el0_and_el2_and_its_exceptions() {
        let (mut at_el0, mut returns, mut to_el2, mut illegal) = (0u64, 0u64, 0u64, 0u64);
        let mut causes = std::collections::HashSet::new();
        for seed in 0..30 {
            let mut generator = Generator::new(seed);
            generator.lead = crate::oracle::lead::Lead::Max;
            generator.features = sysreg::V8_5_EL2.features;
            generator.el2 = true;
            let words = generator.system_image(BASE, 600);
            let mut data = vec![0u8; 0x8000];
            data[..words.len() * 4].copy_from_slice(&asm::bytes(&words));
            let mut state = State::reset_at_el2(BASE + TABLE_BYTES, &sysreg::V8_5_EL2);
            let (x, sp, nzcv) = generator.registers((BASE + TABLE_BYTES, 2400));
            for (n, value) in x.iter().enumerate() {
                state.set_x(n, *value);
            }
            state.set_sp(sp);
            state.set_nzcv(nzcv);
            let mut cpu = Cpu::new(FlatMemory::new(BASE, data), state);
            cpu.clock = Clock::Manual(ROUND_COUNT);
            for _ in 0..3000 {
                let level = cpu.state.context.el;
                match cpu.step() {
                    Ok(()) => {}
                    Err(Stop::Hypercall { pc, .. }) => cpu.refuse_hypercall(pc),
                    Err(stop) => panic!("seed {seed}: {stop:?} at {:#x}", cpu.state.pc()),
                }
                assert_ne!(cpu.state.context.el, 1, "seed {seed}");
                at_el0 += u64::from(cpu.state.context.el == 0);
                returns += u64::from(level == 2 && cpu.state.context.el == 0);
                if let Some(taken) = cpu.taken {
                    to_el2 += u64::from(cpu.state.context.el == 2);
                    if let Cause::Exception(exception) = taken.cause {
                        illegal += u64::from(exception == Exception::IllegalState);
                        causes.insert(std::mem::discriminant(&exception));
                    }
                }
                // Past the prelude, HCR_EL2 keeps E2H and TGE.
                if cpu.state.pc() > BASE + TABLE_BYTES + 32 {
                    assert!(cpu.state.host() || cpu.state.context.el == 0);
                }
            }
        }
        assert!(at_el0 > 3000, "{at_el0}");
        assert!(returns > 50, "{returns}");
        assert!(to_el2 > 3000, "{to_el2}");
        assert!(illegal > 20, "{illegal}");
        assert!(causes.contains(&std::mem::discriminant(&Exception::HypervisorCall(0))));
        assert!(causes.contains(&std::mem::discriminant(&Exception::SupervisorCall(0))));
    }
}
