//! The vector instructions of an unpacker on the host's vector
//! instructions (card #3119): a small program of our own with the classes
//! that a decompressor of a guest kernel runs most (moves of bytes across
//! two registers, table lookups, bit counts, sums across lanes, shifts by a
//! register, compares, narrowing), compiled and in the interpreter.

use vmlab_hv_tcg::{FlatMemory, Memory};
use vmlab_hv_tcg_aarch64::oracle::asm;
use vmlab_hv_tcg_aarch64::{Cpu, State, Stop};

const BASE: u64 = 0x4000_0000;
const SOURCE: u64 = BASE + 0x1_0000;
const TARGET: u64 = BASE + 0x2_0000;
const BLOCKS: u64 = 1024;
const HVC: u32 = 0xd400_0002;

/// `base` with its registers.
fn op(base: u32, rd: u32, rn: u32, rm: u32) -> u32 {
    base | rm << 16 | rn << 5 | rd
}

/// The loop: 16 bytes in, 16 bytes out, and every result goes into the
/// next round through v7 and x3.
fn program() -> Vec<u32> {
    let body = [
        op(0x3cc1_0400, 0, 1, 0),    //      ldr q0, [x1], #16
        op(0x0e20_5800, 1, 0, 0),    //      cnt v1.8b, v0.8b
        op(0x2e30_3800, 1, 1, 0),    //      uaddlv h1, v1.8b
        op(0x1e26_0000, 4, 1, 0),    //      fmov w4, s1
        op(0x8b00_0000, 3, 3, 4),    //      add x3, x3, x4
        op(0x6e00_2800, 2, 0, 7),    //      ext v2.16b, v0.16b, v7.16b, #5
        op(0x4e00_0000, 3, 2, 0),    //      tbl v3.16b, {v2.16b}, v0.16b
        op(0x4e00_2000, 4, 2, 7),    //      tbl v4.16b, {v2.16b, v3.16b}, v7.16b
        op(0x6e20_4400, 5, 0, 4),    //      ushl v5.16b, v0.16b, v4.16b
        op(0x6e20_8800, 6, 0, 0),    //      cmge v6.16b, v0.16b, #0
        op(0x4e20_5800, 16, 6, 0),   //     cnt v16.16b, v6.16b
        op(0x0e00_5800, 17, 5, 16),  //    uzp2 v17.8b, v5.8b, v16.8b
        op(0x0e21_2800, 18, 3, 0),   //     xtn v18.8b, v3.8h
        op(0x2f20_a400, 19, 18, 0),  //    ushll v19.2d, v18.2s, #0
        op(0x4e00_7800, 20, 17, 18), //   zip2 v20.16b, v17.16b, v18.16b
        op(0x6e31_a800, 21, 5, 0),   //     uminv b21, v5.16b
        op(0x2e20_2800, 22, 17, 0),  //    uaddlp v22.4h, v17.8b
        op(0x6ea0_3c00, 23, 19, 22), //   cmhs v23.4s, v19.4s, v22.4s
        op(0x6e20_1c00, 7, 7, 5),    //      eor v7.16b, v7.16b, v5.16b
        op(0x4e20_8400, 7, 7, 19),   //     add v7.16b, v7.16b, v19.16b
        op(0x6e20_1c00, 7, 7, 23),   //     eor v7.16b, v7.16b, v23.16b
        op(0x4e20_8400, 7, 7, 21),   //     add v7.16b, v7.16b, v21.16b
        op(0x6e20_1c00, 7, 7, 20),   //     eor v7.16b, v7.16b, v20.16b
        op(0x3c81_0400, 7, 2, 0),    //      str q7, [x2], #16
        0xf100_0400,                 //      subs x0, x0, #1
    ];
    let back = -(body.len() as i32) as u32 & 0x7_ffff;
    let mut words = body.to_vec();
    words.extend([0x5400_0001 | back << 5, HVC]); // b.ne, hvc
    words
}

fn run(jit: bool, rounds: u32) -> (Cpu<FlatMemory>, Vec<u8>, std::time::Duration) {
    let mut data = vec![0u8; 0x3_0000];
    let words = asm::bytes(&program());
    data[..words.len()].copy_from_slice(&words);
    let mut value = 0x3119_u64;
    for byte in &mut data[(SOURCE - BASE) as usize..][..16 * BLOCKS as usize] {
        value ^= value << 13;
        value ^= value >> 7;
        value ^= value << 17;
        // Many of the bytes are indices of a table and amounts of shifts.
        *byte = if value & 0x300 == 0 {
            value as u8
        } else {
            value as u8 & 0x1f
        };
    }
    let mut cpu = Cpu::new(FlatMemory::new(BASE, data), State::reset(BASE));
    cpu.set_jit(jit).expect("a code region");
    cpu.state.enable_fp();
    let started = std::time::Instant::now();
    for _ in 0..rounds {
        cpu.state.set_pc(BASE);
        cpu.state.set_x(0, BLOCKS);
        cpu.state.set_x(1, SOURCE);
        cpu.state.set_x(2, TARGET);
        assert!(matches!(cpu.run(100_000), Stop::Hypercall { .. }));
    }
    let time = started.elapsed();
    let mut written = vec![0u8; 16 * BLOCKS as usize];
    cpu.memory.read(TARGET, &mut written).expect("RAM");
    (cpu, written, time)
}

#[test]
fn an_unpacking_loop_leaves_what_the_interpreter_leaves() {
    let (plain, expected, _) = run(false, 2);
    let (compiled, written, _) = run(true, 2);
    assert_eq!(compiled.jit_counts().interpreted_instructions, 0);
    assert!(written == expected, "the bytes that the loop wrote");
    assert_eq!(compiled.state.slots, plain.state.slots);
    assert!(expected.iter().any(|byte| *byte != expected[0]));
}

/// The host time of the loop, for a comparison of two builds:
/// `cargo test --release --test lanes -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement"]
fn the_time_of_an_unpacking_loop() {
    let mut times: Vec<f64> = (0..5)
        .map(|_| run(true, 200).2.as_nanos() as f64 / f64::from(200 * BLOCKS as u32 * 16))
        .collect();
    times.sort_by(f64::total_cmp);
    eprintln!("{:.2} ns for a byte (median of {times:.2?})", times[2]);
}

/// `EXT` at every amount and width, in the interpreter and in compiled code:
/// the bytes of `Rm:Rn` from the byte that it names, and Rd may be a source.
#[test]
fn ext_takes_the_bytes_of_two_registers() {
    let n: [u8; 16] = std::array::from_fn(|at| at as u8 + 0x81);
    let m: [u8; 16] = std::array::from_fn(|at| at as u8 + 0x21);
    for (base, bytes) in [(0x2e00_0000, 8usize), (0x6e00_0000, 16)] {
        for amount in 0..bytes {
            let mut expected = [0u8; 16];
            for (at, byte) in expected.iter_mut().enumerate().take(bytes) {
                let from = at + amount;
                *byte = if from < bytes {
                    n[from]
                } else {
                    m[from - bytes]
                };
            }
            for rd in [0, 1, 2] {
                for jit in [false, true] {
                    let words = [op(base | (amount as u32) << 11, rd, 1, 2), HVC];
                    let mut data = vec![0u8; 0x1000];
                    data[..8].copy_from_slice(&asm::bytes(&words));
                    let mut cpu = Cpu::new(FlatMemory::new(BASE, data), State::reset(BASE));
                    cpu.set_jit(jit).expect("a code region");
                    cpu.state.enable_fp();
                    cpu.state.set_v(0, u128::MAX);
                    cpu.state.set_v(1, u128::from_le_bytes(n));
                    cpu.state.set_v(2, u128::from_le_bytes(m));
                    assert!(matches!(cpu.run(10), Stop::Hypercall { .. }));
                    assert_eq!(
                        cpu.state.v(rd as usize).to_le_bytes(),
                        expected,
                        "{bytes} bytes from {amount} into v{rd}, jit {jit}"
                    );
                }
            }
        }
    }
}

/// How often `filter` runs its section on a vector: the load and the store
/// of a vector cost more than an operation on it.
const SECTIONS: usize = 8;

/// A filter as the sound path of macOS runs one (card #3430): five
/// multiply-adds of four singles for each vector, the state of the filter
/// in registers, and a gain at the end.
fn filter() -> Vec<u32> {
    let mut words = vec![op(0x3cc1_0400, 0, 1, 0)]; //    ldr q0, [x1], #16
    let section = [
        op(0x6e20_dc00, 5, 0, 16), //                     fmul v5.4s, v0.4s, v16.4s
        op(0x4e20_cc00, 5, 1, 17), //                     fmla v5.4s, v1.4s, v17.4s
        op(0x4e20_cc00, 5, 2, 18), //                     fmla v5.4s, v2.4s, v18.4s
        op(0x4ea0_cc00, 5, 3, 19), //                     fmls v5.4s, v3.4s, v19.4s
        op(0x4ea0_cc00, 5, 4, 20), //                     fmls v5.4s, v4.4s, v20.4s
        op(0x4ea0_1c00, 2, 1, 1),  //                     mov v2.16b, v1.16b
        op(0x4ea0_1c00, 1, 0, 0),  //                     mov v1.16b, v0.16b
        op(0x4ea0_1c00, 4, 3, 3),  //                     mov v4.16b, v3.16b
        op(0x4ea0_1c00, 3, 5, 5),  //                     mov v3.16b, v5.16b
        op(0x4e20_d400, 6, 5, 0),  //                     fadd v6.4s, v5.4s, v0.4s
    ];
    for _ in 0..SECTIONS {
        words.extend(section);
    }
    words.extend([
        op(0x3c81_0400, 6, 2, 0), //                      str q6, [x2], #16
        0xf100_0400,              //                      subs x0, x0, #1
    ]);
    let back = -(words.len() as i32) as u32 & 0x7_ffff;
    words.extend([0x5400_0001 | back << 5, HVC]); // b.ne, hvc
    words
}

/// `filter` over a tone of 440 Hz, and FPSR at its end.
fn filtered(jit: bool, rounds: u32) -> (Vec<u8>, u32, std::time::Duration) {
    let mut data = vec![0u8; 0x3_0000];
    let words = asm::bytes(&filter());
    data[..words.len()].copy_from_slice(&words);
    for (n, sample) in data[(SOURCE - BASE) as usize..][..16 * BLOCKS as usize]
        .chunks_mut(4)
        .enumerate()
    {
        let value = (n as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.244;
        sample.copy_from_slice(&value.to_le_bytes());
    }
    let mut cpu = Cpu::new(FlatMemory::new(BASE, data), State::reset(BASE));
    cpu.set_jit(jit).expect("a code region");
    cpu.state.enable_fp();
    for (register, value) in [(16, 0.52f32), (17, 0.31), (18, 0.12), (19, 0.4), (20, 0.2)] {
        let lane = u128::from(value.to_bits());
        cpu.state
            .set_v(register, lane | lane << 32 | lane << 64 | lane << 96);
    }
    let started = std::time::Instant::now();
    for _ in 0..rounds {
        cpu.state.set_pc(BASE);
        cpu.state.set_x(0, BLOCKS);
        cpu.state.set_x(1, SOURCE);
        cpu.state.set_x(2, TARGET);
        assert!(matches!(cpu.run(1_000_000), Stop::Hypercall { .. }));
    }
    let time = started.elapsed();
    let mut written = vec![0u8; 16 * BLOCKS as usize];
    cpu.memory.read(TARGET, &mut written).expect("RAM");
    (written, cpu.state.fpsr(), time)
}

#[test]
fn a_sound_filter_leaves_what_the_interpreter_leaves() {
    let (expected, flags, _) = filtered(false, 2);
    let (written, compiled, _) = filtered(true, 2);
    assert!(written == expected, "the samples that the filter wrote");
    assert_eq!(compiled, flags);
    assert_eq!(flags & 0x9f, 0x10, "inexact, and nothing else");
}

/// As `the_time_of_an_unpacking_loop`, for the filter.
#[test]
#[ignore = "a measurement"]
fn the_time_of_a_sound_filter() {
    let mut times: Vec<f64> = (0..7)
        .map(|_| {
            filtered(true, 100).2.as_nanos() as f64
                / f64::from(100 * BLOCKS as u32 * 6 * SECTIONS as u32)
        })
        .collect();
    times.sort_by(f64::total_cmp);
    eprintln!(
        "{:.1} ns for a vector operation (median of {times:.1?})",
        times[3]
    );
}
