//! G2b beyond the merge bar (`just tcg-rv64-decode-sweep`): the decoder
//! against the Sail decoder of 3a on the function-field space of every
//! major opcode (`--fields`: opcode, funct3, funct7 and the rs2 field, all
//! of them, with random rd and rs1) or on random 32-bit words
//! (`--count`), on several threads.
#[path = "../tests/common/sail.rs"]
mod sail;

use sail::{SailDecoder, expected};
use std::sync::atomic::{AtomicU64, Ordering};
use vmlab_hv_tcg_rv64::decode::{self, Mnemonic};
use vmlab_hv_tcg_rv64::oracle::stream::Rng;

fn main() {
    let mut count = 0u64;
    let mut seed = 1u64;
    let mut fields = false;
    let mut threads = 8u64;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--count" => count = args.next().unwrap().parse().unwrap(),
            "--seed" => seed = args.next().unwrap().parse().unwrap(),
            "--threads" => threads = args.next().unwrap().parse().unwrap(),
            "--fields" => fields = true,
            other => panic!("unknown argument {other}"),
        }
    }
    let checked = AtomicU64::new(0);
    let differences = AtomicU64::new(0);
    std::thread::scope(|scope| {
        for thread in 0..threads {
            let (checked, differences) = (&checked, &differences);
            scope.spawn(move || {
                let mut sail = SailDecoder::new();
                let mut rng = Rng::new(seed.wrapping_mul(0x1_0000).wrapping_add(thread));
                let words: Box<dyn Iterator<Item = u32>> = if fields {
                    // Opcode, funct3, funct7, rs2: 2^20 words, split by thread.
                    Box::new(
                        (0..1u32 << 20)
                            .filter(move |i| u64::from(*i) % threads == thread)
                            .map(move |i| {
                                let opcode = i & 0x1f;
                                let funct3 = (i >> 5) & 7;
                                let funct7 = (i >> 8) & 0x7f;
                                let rs2 = (i >> 15) & 0x1f;
                                (funct7 << 25)
                                    | (rs2 << 20)
                                    | ((i.wrapping_mul(2654435761) >> 7) & 0x1f) << 15
                                    | (funct3 << 12)
                                    | ((i.wrapping_mul(40503) >> 3) & 0x1f) << 7
                                    | (opcode << 2)
                                    | 3
                            }),
                    )
                } else {
                    let share = count / threads + u64::from(thread < count % threads);
                    Box::new((0..share).map(move |_| rng.next_u64() as u32 | 3))
                };
                for word in words {
                    let value = sail.decode(word);
                    let want = expected(&value);
                    let got = decode::decode(word as u16, (word >> 16) as u16);
                    let agrees = match &want {
                        None => got.mnemonic == Mnemonic::Illegal,
                        Some(want) => *want == got,
                    };
                    if !agrees && differences.fetch_add(1, Ordering::Relaxed) < 20 {
                        println!(
                            "{word:#010x}: core {got:?}\n    want {want:?}\n    sail {value:?}"
                        );
                    }
                    checked.fetch_add(1, Ordering::Relaxed);
                }
            });
        }
    });
    let (checked, differences) = (checked.into_inner(), differences.into_inner());
    println!("{checked} 32-bit words, {differences} differences");
    if differences > 0 {
        std::process::exit(1);
    }
}
