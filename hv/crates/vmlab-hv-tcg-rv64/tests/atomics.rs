//! The A extension of card C2 (DESIGN.md G9) on the run loop: the rules of
//! the reservation that the model of `rv64-3b.json` has, which a lockstep
//! of one hart cannot show all of, and the stress test of the row: `lr`,
//! `sc` and the AMOs of two harts on two threads over `SharedMemory`.
use vmlab_hv_tcg::{FlatMemory, Memory, SharedMemory};
use vmlab_hv_tcg_rv64::decode::Mnemonic::{self, *};
use vmlab_hv_tcg_rv64::oracle::stream::encode;
use vmlab_hv_tcg_rv64::{Cpu, Exception, Exit, Trap};

const BASE: u64 = 0x8000_0000;
const DATA: u64 = BASE + 0x2000;
const ECALL: u32 = 0x0000_0073;

/// One instruction of a test program: a mnemonic and its operands, or a
/// branch to the instruction of the index `target`.
enum Line {
    Op(Mnemonic, u8, u8, u8, i64),
    Branch(Mnemonic, u8, u8, usize),
    Ecall,
}

fn assemble(lines: &[Line]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let word = match *line {
            Line::Op(m, rd, rs1, rs2, imm) => encode(m, rd, rs1, rs2, imm),
            Line::Branch(m, rs1, rs2, target) => {
                encode(m, 0, rs1, rs2, (target as i64 - index as i64) * 4)
            }
            Line::Ecall => Some(ECALL),
        }
        .expect("an encoding");
        bytes.extend(word.to_le_bytes());
    }
    bytes
}

fn memory(code: &[u8]) -> FlatMemory {
    let mut data = vec![0u8; 0x4000];
    data[..code.len()].copy_from_slice(code);
    FlatMemory::new(BASE, data)
}

fn read_u64(memory: &mut impl Memory, address: u64) -> u64 {
    let mut bytes = [0u8; 8];
    memory.read(address, &mut bytes).unwrap();
    u64::from_le_bytes(bytes)
}

/// Run `cpu` to its `ecall`.
fn run_to_ecall<M: Memory>(cpu: &mut Cpu<M>) {
    cpu.trap_exits = true;
    assert_eq!(
        cpu.run(u64::MAX),
        Exit::Trap(Trap::new(Exception::MachineCall, 0))
    );
}

#[test]
fn the_reservation_follows_the_model_of_rv64_3b() {
    use Line::*;
    // x10 = DATA, x11 = DATA + 0x100, x5 = 7.
    let program = assemble(&[
        // An sc without an lr fails and writes nothing: x20 = 1.
        Op(ScD, 20, 10, 5, 0),
        // lr.d; a store of this hart in the same granule; sc.d at the same
        // address: the hart keeps its reservation, x21 = 0.
        Op(LrD, 0, 10, 0, 0),
        Op(Sd, 0, 11, 5, 0),
        Op(ScD, 21, 10, 5, 0),
        // The sc ended the reservation: x22 = 1.
        Op(ScD, 22, 10, 5, 0),
        // lr.d at DATA; sc.w at DATA + 4, in the same set of 8 bytes:
        // x23 = 0.
        Op(LrD, 0, 10, 0, 0),
        Op(Addi, 12, 10, 0, 4),
        Op(ScW, 23, 12, 5, 0),
        // lr.d at DATA; sc.d at DATA + 8, another set: x24 = 1.
        Op(LrD, 0, 10, 0, 0),
        Op(Addi, 12, 10, 0, 8),
        Op(ScD, 24, 12, 5, 0),
        // An AMO of this hart keeps the reservation too: x25 = 0.
        Op(LrW, 0, 10, 0, 0),
        Op(AmoaddD, 0, 11, 5, 0),
        Op(ScW, 25, 10, 5, 0),
        Ecall,
    ]);
    let mut cpu = Cpu::new(memory(&program));
    cpu.state.pc = BASE;
    cpu.state.x[10] = DATA;
    cpu.state.x[11] = DATA + 0x100;
    cpu.state.x[5] = 7;
    run_to_ecall(&mut cpu);
    assert_eq!(&cpu.state.x[20..26], &[1, 0, 1, 0, 1, 0]);
    // Each sc that succeeded stored 7: the sc.d at DATA, then the sc.w at
    // DATA + 4 over its high half, then the sc.w at DATA.
    assert_eq!(read_u64(&mut cpu.memory, DATA), 7 | 7 << 32);
    assert_eq!(read_u64(&mut cpu.memory, DATA + 8), 0);
    assert_eq!(read_u64(&mut cpu.memory, DATA + 0x100), 14);
    assert_eq!(cpu.reservation, None);
}

#[test]
fn a_write_of_another_hart_ends_the_reservation() {
    use Line::*;
    let lr = assemble(&[Op(LrD, 6, 10, 0, 0), Ecall]);
    let sc = assemble(&[Op(ScD, 7, 10, 5, 0), Ecall]);
    let store = assemble(&[Op(Sw, 0, 11, 5, 0), Ecall]);
    let mut code = vec![0u8; 0x300];
    code[..lr.len()].copy_from_slice(&lr);
    code[0x100..0x100 + sc.len()].copy_from_slice(&sc);
    code[0x200..0x200 + store.len()].copy_from_slice(&store);
    let shared = SharedMemory::new(memory(&code));
    let mut zero = Cpu::new(shared.clone());
    let mut one = Cpu::new(shared.clone());
    for cpu in [&mut zero, &mut one] {
        cpu.state.x[10] = DATA;
        cpu.state.x[11] = DATA + 0x40;
        cpu.state.x[5] = 9;
    }
    zero.state.pc = BASE;
    run_to_ecall(&mut zero);
    assert!(zero.reservation.is_some());
    // The other hart stores into the reservation granule of the memory.
    one.state.pc = BASE + 0x200;
    run_to_ecall(&mut one);
    zero.state.pc = BASE + 0x100;
    run_to_ecall(&mut zero);
    assert_eq!(zero.state.x[7], 1, "the sc after the other hart's store");
    assert_eq!(read_u64(&mut zero.memory, DATA), 0);
    // Without the store between them, the pair succeeds.
    zero.state.pc = BASE;
    run_to_ecall(&mut zero);
    zero.state.pc = BASE + 0x100;
    run_to_ecall(&mut zero);
    assert_eq!(zero.state.x[7], 0);
    assert_eq!(read_u64(&mut zero.memory, DATA), 9);
}

#[test]
fn a_misaligned_atomic_is_an_access_fault_at_its_instruction() {
    use Line::*;
    // The instruction of A is inside the block of the `addi` (phase 3c C2):
    // its fault leaves that block, on the interpreter and in compiled code.
    let cases = [(LrW, false), (ScD, true), (AmoaddW, true), (AmoswapD, true)];
    for ((m, store), jit) in cases
        .into_iter()
        .flat_map(|case| [(case, false), (case, true)])
    {
        // An lr has no rs2 field.
        let rs2 = if m == LrW { 0 } else { 5 };
        let program = assemble(&[Op(Addi, 1, 1, 0, 1), Op(m, 6, 10, rs2, 0), Ecall]);
        let mut cpu = Cpu::new(memory(&program));
        cpu.set_jit(jit);
        cpu.state.pc = BASE;
        cpu.state.x[10] = DATA + 2;
        cpu.trap_exits = true;
        let cause = if store {
            Exception::StoreAccess
        } else {
            Exception::LoadAccess
        };
        assert_eq!(
            cpu.run(u64::MAX),
            Exit::Trap(Trap::new(cause, DATA + 2)),
            "{m:?}, jit {jit}"
        );
        assert_eq!(cpu.state.pc, BASE + 4, "{m:?}, jit {jit}");
        assert_eq!(cpu.state.x[1], 1, "{m:?}, jit {jit}");
        assert_eq!(cpu.state.instret, 1, "{m:?}, jit {jit}");
    }
}

/// The stress test of row C2: two and four harts on as many threads over
/// one `SharedMemory`, each `ITERATIONS` times: an `amoadd.d` on one
/// counter, an `lr.d`/`sc.d` loop on a second, a spinlock of `amoswap.w`
/// around a plain load and store of a third, and an `amoor.w` of its own
/// bit. A lost update on any of them shows in the totals. With the JIT on
/// the instructions of A are calls of compiled code (phase 3c C2, R4).
#[test]
fn two_and_four_harts_lose_no_update_through_lr_sc_and_the_amos() {
    use Line::*;
    const ITERATIONS: u64 = 20_000;
    let (amo, lrsc, lock, plain, flags) =
        (DATA, DATA + 0x1000, DATA + 0x80, DATA + 0xc0, DATA + 0x100);
    // x5 = 1, x8 = the count, x10..x14 the addresses, x15 the bit of the
    // hart.
    let program = assemble(&[
        /* 0 */ Op(AmoaddD, 0, 10, 5, 0),
        /* 1 */ Op(LrD, 6, 11, 0, 0),
        /* 2 */ Op(Addi, 6, 6, 0, 1),
        /* 3 */ Op(ScD, 7, 11, 6, 0),
        /* 4 */ Branch(Bne, 7, 0, 1),
        /* 5 */ Op(AmoswapW, 28, 12, 5, 0),
        /* 6 */ Branch(Bne, 28, 0, 5),
        /* 7 */ Op(Ld, 29, 13, 0, 0),
        /* 8 */ Op(Addi, 29, 29, 0, 1),
        /* 9 */ Op(Sd, 0, 13, 29, 0),
        /* 10 */ Op(AmoswapW, 0, 12, 0, 0),
        /* 11 */ Op(AmoorW, 0, 14, 15, 0),
        /* 12 */ Op(Addi, 8, 8, 0, -1),
        /* 13 */ Branch(Bne, 8, 0, 0),
        /* 14 */ Ecall,
    ]);
    // On the interpreter of the block form, and with the JIT forms on (C8).
    for (harts, jit) in [(2u64, false), (2, true), (4, false), (4, true)] {
        let shared = SharedMemory::new(memory(&program));
        std::thread::scope(|scope| {
            for hart in 0..harts {
                let memory = shared.clone();
                scope.spawn(move || {
                    let mut cpu = Cpu::new(memory);
                    cpu.set_jit(jit);
                    cpu.state.pc = BASE;
                    cpu.state.x[5] = 1;
                    cpu.state.x[8] = ITERATIONS;
                    cpu.state.x[10] = amo;
                    cpu.state.x[11] = lrsc;
                    cpu.state.x[12] = lock;
                    cpu.state.x[13] = plain;
                    cpu.state.x[14] = flags;
                    cpu.state.x[15] = 1 << hart;
                    run_to_ecall(&mut cpu);
                });
            }
        });
        let mut memory = shared;
        assert_eq!(
            read_u64(&mut memory, amo),
            harts * ITERATIONS,
            "amoadd.d, {harts} harts, jit {jit}"
        );
        assert_eq!(
            read_u64(&mut memory, lrsc),
            harts * ITERATIONS,
            "lr.d and sc.d, {harts} harts, jit {jit}"
        );
        assert_eq!(
            read_u64(&mut memory, plain),
            harts * ITERATIONS,
            "the spinlock, {harts} harts, jit {jit}"
        );
        assert_eq!(
            read_u64(&mut memory, lock),
            0,
            "the lock is free, {harts} harts, jit {jit}"
        );
        assert_eq!(
            read_u64(&mut memory, flags),
            (1 << harts) - 1,
            "amoor.w, {harts} harts, jit {jit}"
        );
    }
}
