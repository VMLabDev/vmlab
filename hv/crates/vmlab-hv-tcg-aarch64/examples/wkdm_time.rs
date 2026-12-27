//! The time of one `wkdmc` and one `wkdmd` (card #3485): the instructions in
//! the loop of the core with the JIT on, on made-up pages.
//!
//! Usage: `cargo run --release -p vmlab-hv-tcg-aarch64 --example wkdm_time`

use std::time::Instant;

use vmlab_hv_tcg::{FlatMemory, Memory};
use vmlab_hv_tcg_aarch64::oracle::asm;
use vmlab_hv_tcg_aarch64::sysreg::APPLE_M1_FIRESTORM;
use vmlab_hv_tcg_aarch64::wkdm::{FULL, PAGE, compress, fuzzing};
use vmlab_hv_tcg_aarch64::{Cpu, State, Stop};

const RAM: u64 = 0x4000_0000;
const PAGE_AT: u64 = RAM + 0x1_0000;
const DATA_AT: u64 = RAM + 0x2_0000;
const SMC: u32 = 0xd400_0003;
const CALLS: u32 = 5000;

fn time(name: &str, word: u32, from: u64, to: u64, parts: &[(u64, &[u8])]) {
    let mut cpu = Cpu::new(
        FlatMemory::new(RAM, vec![0; 0x10_0000]),
        State::reset_at_el2(RAM, &APPLE_M1_FIRESTORM),
    );
    cpu.set_jit(true).expect("the JIT starts");
    cpu.memory
        .write(RAM, &asm::bytes(&[word, SMC]))
        .expect("RAM");
    for (at, bytes) in parts {
        cpu.memory.write(*at, bytes).expect("RAM");
    }
    let start = Instant::now();
    for _ in 0..CALLS {
        cpu.state.set_pc(RAM);
        cpu.state.set_x(0, from);
        cpu.state.set_x(1, to);
        assert!(matches!(cpu.run(100), Stop::Hypercall { .. }));
    }
    let each = start.elapsed().as_secs_f64() * 1e6 / f64::from(CALLS);
    println!("{name}: {each:.1} us, the result {:#x}", cpu.state.x(0));
}

fn main() {
    let mut text = [0; PAGE];
    let words = b"the quick brown fox jumps over the lazy dog, ";
    for (byte, letter) in text.iter_mut().zip(words.iter().cycle()) {
        *byte = *letter;
    }
    let mut noise = [0; PAGE];
    for (index, word) in noise.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        *word = (index as u32 + 1).wrapping_mul(0x9e37_79b1).to_le_bytes();
    }
    for (name, page) in [
        ("zero", [0; PAGE]),
        ("one value", [0x5a; PAGE]),
        ("text", text),
        ("mixed", fuzzing::page()),
        ("random", noise),
    ] {
        let parts: [(u64, &[u8]); 1] = [(PAGE_AT, &page)];
        time(
            &format!("wkdmc {name}"),
            0x0020_0820,
            PAGE_AT,
            DATA_AT,
            &parts,
        );
        let mut data = [0; PAGE];
        let packed = compress(&page, &mut data);
        if packed.status != FULL {
            let count = packed.bytes;
            let parts: [(u64, &[u8]); 1] = [(DATA_AT, &data[..count])];
            time(
                &format!("wkdmd {name}"),
                0x0020_0c20,
                DATA_AT,
                PAGE_AT,
                &parts,
            );
        }
    }
}
