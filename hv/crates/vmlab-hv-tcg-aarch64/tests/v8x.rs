//! The sets of card Y3 of phase-aarch64-v8x on the model `vmlab-v8.5`: the
//! ordered loads and stores of LOR, LRCPC and LRCPC2, the flag manipulation
//! of FlagM and FlagM2, `SB`, PSTATE.DIT and PSTATE.SSBS, and the LORegions
//! registers. Each runs on the interpreter, the JIT and the JIT with K3,
//! and takes the Undefined Instruction exception on `vmlab-v8.0`. The flags
//! are checked against a model of them written here a second time. The
//! lockstep against QEMU is the proof (VERIFICATION.md); this test keeps
//! the lifters where the lockstep left them, without QEMU.

use vmlab_hv_tcg::{FlatMemory, Memory};
use vmlab_hv_tcg_aarch64::exception::{self, Cause, Exception};
use vmlab_hv_tcg_aarch64::oracle::asm;
use vmlab_hv_tcg_aarch64::oracle::jitdiff::Runner;
use vmlab_hv_tcg_aarch64::sysreg::{self, CpuModel, V8_0, V8_5, reg};
use vmlab_hv_tcg_aarch64::{Cpu, Record, State, Stop, decode_for, with_field};

const BASE: u64 = 0x4000_0000;
const DATA: u64 = BASE + 0x2000;
const SIZE: usize = 0x4000;
const TABLE: u64 = BASE + 0x1000;
/// `HVC #0`: the end of a program, and every entry of the vector table.
const END: u32 = 0xd400_0002;

const MRS_NZCV: u32 = 0xd53b_4200;
const MSR_NZCV: u32 = 0xd51b_4200;
const DIT: u16 = 0xda15;
const SSBS: u16 = 0xda16;
const LORC_EL1: u16 = 0xc523;
const LORID_EL1: u16 = 0xc527;

/// The word of `record` with these fields and every other free bit zero,
/// which `vmlab-v8.5` decodes as that record.
fn word(record: Record, fields: &[(&str, u32)]) -> u32 {
    let mut word = record.info().value;
    for (name, value) in fields {
        word = with_field(record, name, word, *value)
            .unwrap_or_else(|| panic!("{} has no field {name}", record.name()));
    }
    assert_eq!(
        decode_for(word, V8_5.features).map(|decoded| decoded.record),
        Some(record),
        "{word:08x} is not {}",
        record.name()
    );
    word
}

fn image(words: &[u32]) -> Vec<u8> {
    let mut data = vec![0u8; SIZE];
    for index in 0..0x2000 / 4 {
        let word = words.get(index).copied().unwrap_or(END);
        data[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    // The byte at DATA + n is n.
    for (index, byte) in data.iter_mut().enumerate().skip(0x2000) {
        *byte = index as u8;
    }
    data
}

fn cpu(model: &'static CpuModel, words: &[u32], runner: Runner) -> Cpu<FlatMemory> {
    let mut state = State::reset_as(BASE, model);
    state.system.regs[reg::VBAR_EL1] = TABLE;
    let mut cpu = Cpu::new(FlatMemory::new(BASE, image(words)), state);
    runner.apply(&mut cpu);
    cpu
}

/// Run to the end word. `Some(exception)`: the guest took one.
fn run(cpu: &mut Cpu<impl Memory>) -> Option<Exception> {
    let stop = cpu.run(10_000);
    assert!(matches!(stop, Stop::Hypercall { .. }), "{stop:?}");
    cpu.taken.map(|taken| match taken.cause {
        Cause::Exception(exception) => exception,
        cause => panic!("{cause:?}"),
    })
}

fn pattern(offset: u64, bytes: u32) -> u64 {
    (0..u64::from(bytes)).fold(0, |value, index| {
        value | ((offset + index) & 0xff) << (8 * index)
    })
}

/// The fixed bits of `record` with `bits`, which `vmlab-v8.5` decodes as
/// that record.
fn fixed(record: Record, bits: u32) -> u32 {
    let word = record.info().value | bits;
    assert_eq!(
        decode_for(word, V8_5.features).map(|decoded| decoded.record),
        Some(record),
        "{word:08x}"
    );
    word
}

/// `LDLAR`, `STLLR`: the ten should-be-one bits are ones.
fn lor(record: Record, rt: u32, rn: u32) -> u32 {
    fixed(record, 0x001f_7c00 | rn << 5 | rt)
}

/// `LDAPR`: the bits 20 to 16 are ones.
fn ldapr(record: Record, rt: u32, rn: u32) -> u32 {
    fixed(record, 0x001f_0000 | rn << 5 | rt)
}

fn unscaled(record: Record, rt: u32, rn: u32, offset: i32) -> u32 {
    word(
        record,
        &[("rt", rt), ("rn", rn), ("offset", offset as u32 & 0x1ff)],
    )
}

#[test]
fn the_ordered_loads_and_stores_move_their_bytes() {
    let program = [
        ldapr(Record::LDAPRB, 1, 10),
        ldapr(Record::LDAPRH, 2, 10),
        ldapr(Record::LDAPRW, 3, 10),
        ldapr(Record::LDAPRX, 4, 10),
        lor(Record::LDLARX, 5, 10),
        lor(Record::LDLARH, 6, 10),
        unscaled(Record::LDAPURXi, 7, 10, -16),
        unscaled(Record::LDAPURSBXi, 8, 11, 1),
        unscaled(Record::LDAPURSHWi, 9, 11, 1),
        unscaled(Record::LDAPURSWi, 13, 10, 0x70),
        lor(Record::STLLRW, 20, 12),
        unscaled(Record::STLURHi, 21, 12, 6),
        unscaled(Record::STLURXi, 22, 12, -8),
        END,
    ];
    for runner in Runner::ALL {
        let mut cpu = cpu(&V8_5, &program, runner);
        cpu.state.set_x(10, DATA + 0x10);
        cpu.state.set_x(11, DATA + 0x7f);
        cpu.state.set_x(12, DATA + 0x100);
        cpu.state.set_x(20, 0xaabb_ccdd_1122_3344);
        cpu.state.set_x(21, 0x5566);
        cpu.state.set_x(22, 0x0102_0304_0506_0708);
        assert_eq!(run(&mut cpu), None, "{runner:?}");
        let x = |n| cpu.state.x(n);
        assert_eq!(x(1), pattern(0x10, 1));
        assert_eq!(x(2), pattern(0x10, 2));
        assert_eq!(x(3), pattern(0x10, 4));
        assert_eq!(x(4), pattern(0x10, 8));
        assert_eq!(x(5), pattern(0x10, 8));
        assert_eq!(x(6), pattern(0x10, 2));
        assert_eq!(x(7), pattern(0x00, 8));
        // The byte 0x80 and the halfword 0x8180 with their sign.
        assert_eq!(x(8), 0xffff_ffff_ffff_ff80);
        assert_eq!(x(9), 0xffff_8180);
        // The word 0x83828180 with its sign into 64 bits.
        assert_eq!(x(13), 0xffff_ffff_8382_8180);
        let mut bytes = [0u8; 16];
        cpu.memory.read(DATA + 0xf8, &mut bytes).unwrap();
        assert_eq!(&bytes[..8], &0x0102_0304_0506_0708u64.to_le_bytes());
        assert_eq!(&bytes[8..12], &0x1122_3344u32.to_le_bytes());
        cpu.memory.read(DATA + 0x106, &mut bytes[..2]).unwrap();
        assert_eq!(&bytes[..2], &0x5566u16.to_le_bytes());
    }
}

#[test]
fn an_ordered_access_that_is_not_aligned_faults_and_vmlab_v8_0_has_none() {
    for runner in Runner::ALL {
        // LDAPUR of four bytes one byte past a multiple of four.
        let mut unaligned = cpu(&V8_5, &[unscaled(Record::LDAPURi, 1, 10, 1), END], runner);
        unaligned.state.set_x(10, DATA);
        match run(&mut unaligned) {
            Some(Exception::DataAbort { status, .. }) => assert_eq!(status, 0x21),
            other => panic!("{other:?}"),
        }
        assert_eq!(unaligned.state.x(1), 0);
        for program in [
            ldapr(Record::LDAPRX, 1, 10),
            lor(Record::LDLARX, 1, 10),
            lor(Record::STLLRX, 1, 10),
            unscaled(Record::LDAPURXi, 1, 10, 8),
            unscaled(Record::STLURWi, 1, 10, 8),
        ] {
            let mut old = cpu(&V8_0, &[program, END], runner);
            old.state.set_x(10, DATA);
            assert_eq!(run(&mut old), Some(Exception::Undefined), "{program:08x}");
        }
    }
}

/// NZCV after each flag instruction, written a second time.
fn expected(record: Record, nzcv: u8, x: u64, fields: (u32, u32)) -> u8 {
    let (n, z, c, v) = (nzcv >> 3 & 1, nzcv >> 2 & 1, nzcv >> 1 & 1, nzcv & 1);
    let pack = |n: u8, z: u8, c: u8, v: u8| n << 3 | z << 2 | c << 1 | v;
    match record {
        Record::CFINV => pack(n, z, c ^ 1, v),
        Record::RMIF => {
            let (shift, mask) = fields;
            let rotated = x.rotate_right(shift) as u8 & 15;
            (nzcv & !(mask as u8) & 15) | (rotated & mask as u8)
        }
        Record::SETF8 | Record::SETF16 => {
            let width = if record == Record::SETF8 { 8 } else { 16 };
            let top = (x >> (width - 1) & 1) as u8;
            let above = (x >> width & 1) as u8;
            let zero = u8::from(x & ((1 << width) - 1) == 0);
            pack(top, zero, c, above ^ top)
        }
        Record::AXFLAG => pack(0, z | v, c & (v ^ 1), 0),
        Record::XAFLAG => pack((c ^ 1) & (z ^ 1), z & c, c | z, (c ^ 1) & z),
        _ => unreachable!(),
    }
}

#[test]
fn the_flag_instructions_write_the_flags_of_their_definition() {
    let values = [
        0u64,
        1,
        0x7f,
        0x80,
        0xff,
        0x100,
        0x17f,
        0x180,
        0x7fff,
        0x8000,
        0xffff,
        0x1_0000,
        0x1_8000,
        0xdead_beef_0123_4567,
        u64::MAX,
    ];
    let mut cases = vec![
        (Record::CFINV, word(Record::CFINV, &[]), (0, 0)),
        (Record::SETF8, word(Record::SETF8, &[("rn", 1)]), (0, 0)),
        (Record::SETF16, word(Record::SETF16, &[("rn", 1)]), (0, 0)),
        (Record::AXFLAG, word(Record::AXFLAG, &[]), (0, 0)),
        (Record::XAFLAG, word(Record::XAFLAG, &[]), (0, 0)),
    ];
    for (shift, mask) in [
        (0, 15),
        (1, 5),
        (3, 10),
        (17, 8),
        (63, 1),
        (32, 0),
        (60, 15),
    ] {
        let rmif = word(Record::RMIF, &[("rn", 1), ("imm", shift), ("mask", mask)]);
        cases.push((Record::RMIF, rmif, (shift, mask)));
    }
    for runner in Runner::ALL {
        for (record, instruction, fields) in &cases {
            for nzcv in 0..16u8 {
                for x in values {
                    let want = expected(*record, nzcv, x, *fields);
                    // The flags of the slots, read in the next block.
                    let mut alone = cpu(&V8_5, &[*instruction, END], runner);
                    alone.state.set_x(1, x);
                    alone.state.set_nzcv(nzcv);
                    assert_eq!(run(&mut alone), None);
                    let what = format!("{} {nzcv:04b} {x:#x} {runner:?}", record.name());
                    assert_eq!(alone.state.nzcv(), want, "{what}");
                    // The flags that the block itself set, read in it.
                    let program = [MSR_NZCV | 2, *instruction, MRS_NZCV, END];
                    let mut inside = cpu(&V8_5, &program, runner);
                    inside.state.set_x(1, x);
                    inside.state.set_x(2, u64::from(nzcv) << 28);
                    assert_eq!(run(&mut inside), None);
                    assert_eq!(
                        inside.state.x(0),
                        u64::from(want) << 28,
                        "{what} in a block"
                    );
                }
            }
            let mut old = cpu(&V8_0, &[*instruction, END], runner);
            assert_eq!(
                run(&mut old),
                Some(Exception::Undefined),
                "{}",
                record.name()
            );
        }
    }
}

#[test]
fn sb_is_a_barrier_that_goes_on() {
    let sb = word(Record::SB, &[]);
    for runner in Runner::ALL {
        let mut cpu = cpu(&V8_5, &[sb, asm::movz(1, 5, 0), END], runner);
        assert_eq!(run(&mut cpu), None);
        assert_eq!(cpu.state.x(1), 5);
        let mut old = cpu_old(sb, runner);
        assert_eq!(run(&mut old), Some(Exception::Undefined));
    }
}

fn cpu_old(word: u32, runner: Runner) -> Cpu<FlatMemory> {
    cpu(&V8_0, &[word, END], runner)
}

#[test]
fn dit_and_ssbs_are_bits_of_pstate_that_both_msr_forms_write() {
    // MSR DIT, #1 and MSR SSBS, #1: op0 0, op1 3, CRn 4, op2 2 and 1.
    const MSR_DIT_1: u32 = 0xd503_415f;
    const MSR_SSBS_1: u32 = 0xd503_413f;
    let program = [
        MSR_DIT_1,
        asm::mrs(0, DIT),
        MSR_SSBS_1,
        asm::mrs(1, SSBS),
        asm::msr(DIT, 31),
        asm::mrs(3, DIT),
        END,
    ];
    for runner in Runner::ALL {
        for el0 in [false, true] {
            let mut cpu = cpu(&V8_5, &program, runner);
            if el0 {
                // EL0 with SP_EL0: both are open to it.
                assert!(cpu.state.set_cpsr(0));
            }
            // `HVC` is undefined at EL0: the run ends at the end word with
            // the exception, and the vector table ends it.
            let end = el0.then_some(Exception::Undefined);
            assert_eq!(run(&mut cpu), end, "{runner:?} {el0} {:x?}", cpu.taken);
            if el0 {
                assert_eq!(cpu.taken.unwrap().from, BASE + 4 * 6);
                // The exception saved both bits, which were SSBS alone.
                let spsr = cpu.state.system.regs[reg::SPSR_EL1];
                assert_eq!(spsr & (1 << 24 | 1 << 12), 1 << 12);
            }
            assert_eq!(
                (cpu.state.x(0), cpu.state.x(1), cpu.state.x(3)),
                (1 << 24, 1 << 12, 0)
            );
            assert!(!cpu.state.dit);
            // At EL1 SSBS stays set. The exception from EL0 took DSSBS,
            // which is clear.
            assert_eq!(cpu.state.ssbs, !el0);
            assert_eq!(
                cpu.state.cpsr() & (1 << 24 | 1 << 12),
                u32::from(!el0) << 12
            );
        }
        for word in [MSR_DIT_1, MSR_SSBS_1, asm::mrs(0, DIT), asm::mrs(0, SSBS)] {
            let mut old = cpu_old(word, runner);
            assert_eq!(run(&mut old), Some(Exception::Undefined), "{word:08x}");
        }
    }
}

#[test]
fn an_exception_saves_dit_and_ssbs_clears_dit_and_takes_ssbs_from_dssbs() {
    for dssbs in [false, true] {
        let mut state = State::reset_as(BASE, &V8_5);
        state.dit = true;
        state.ssbs = true;
        if dssbs {
            state.system.regs[reg::SCTLR_EL1] |= sysreg::sctlr::DSSBS;
        }
        let cause = Cause::Exception(Exception::SupervisorCall(0));
        exception::enter(&mut state, cause, BASE);
        let spsr = state.system.regs[reg::SPSR_EL1];
        assert_eq!(spsr & (1 << 24 | 1 << 12), 1 << 24 | 1 << 12);
        assert!(!state.dit);
        assert_eq!(state.ssbs, dssbs);
        // A return takes both from SPSR_EL1.
        state.system.regs[reg::SPSR_EL1] = 0x3c5 | 1 << 24;
        exception::exception_return(&mut state);
        assert!(state.dit && !state.ssbs);
        // A return to an illegal state, here AArch32, leaves both as they
        // are.
        state.system.regs[reg::SPSR_EL1] = 0x3d0 | 1 << 12;
        exception::exception_return(&mut state);
        assert!(state.il && state.dit && !state.ssbs);
    }
    // `vmlab-v8.0` has neither: a saved state with the bits sets nothing.
    let mut state = State::reset_as(BASE, &V8_0);
    state.system.regs[reg::SPSR_EL1] = 0x3c5 | 1 << 24 | 1 << 12;
    exception::exception_return(&mut state);
    assert!(!state.dit && !state.ssbs);
    assert_eq!(state.cpsr(), 0x3c5);
}

#[test]
fn the_loregions_registers_read_as_zero_and_ignore_a_write() {
    let program = [
        asm::movz(1, 1, 0),
        asm::msr(LORC_EL1, 1),
        asm::mrs(2, LORC_EL1),
        asm::mrs(3, LORID_EL1),
        END,
    ];
    for runner in Runner::ALL {
        let mut lor = cpu(&V8_5, &program, runner);
        lor.state.set_x(2, 7);
        lor.state.set_x(3, 7);
        assert_eq!(run(&mut lor), None);
        assert_eq!((lor.state.x(2), lor.state.x(3)), (0, 0));
        // `vmlab-v8.0` has no such register, and EL0 has no access.
        let mut old = cpu_old(asm::mrs(0, LORID_EL1), runner);
        assert_eq!(run(&mut old), Some(Exception::Undefined));
        let mut user = cpu(&V8_5, &[asm::mrs(0, LORC_EL1), END], runner);
        assert!(user.state.set_cpsr(0));
        assert_eq!(run(&mut user), Some(Exception::Undefined));
    }
}

#[test]
fn the_id_registers_of_vmlab_v8_5_name_the_sets_of_card_y3() {
    let state = State::reset_as(BASE, &V8_5);
    let id = |encoding| state.system.regs[sysreg::find(encoding).unwrap()];
    let field = |value: u64, shift: u32| value >> shift & 15;
    // TS 2: FlagM and FlagM2. LRCPC 2 and SB 1. LO 1. DIT 1. SSBS 2.
    assert_eq!(field(id(0xc030), 52), 2);
    assert_eq!(field(id(0xc031), 20), 2);
    assert_eq!(field(id(0xc031), 36), 1);
    assert_eq!(field(id(0xc039), 16), 1);
    assert_eq!(field(id(0xc020), 48), 1);
    assert_eq!(field(id(0xc021), 4), 2);
    // `vmlab-v8.0` is as it was.
    let old = State::reset_as(BASE, &V8_0);
    for encoding in [0xc020, 0xc021, 0xc030, 0xc031, 0xc039] {
        let row = sysreg::find(encoding).unwrap();
        assert_eq!(old.system.regs[row], sysreg::ROWS[row].reset);
    }
}
