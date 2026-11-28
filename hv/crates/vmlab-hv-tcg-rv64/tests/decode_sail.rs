//! G2b: the decoder of the core against the generated Sail decoder of 3a,
//! on every 16-bit word and on a fixed set of 32-bit words: every mnemonic
//! of G2 with its operand fields empty, full and random, every major opcode
//! and minor opcode with boundary function fields, and random words. The
//! sweep over more of the 32-bit space is the recipe `just
//! tcg-rv64-decode-sweep`.
mod common {
    pub mod sail;
}

use common::sail::{SailDecoder, expected};
use vmlab_hv_tcg_rv64::decode::{self, Mnemonic};
use vmlab_hv_tcg_rv64::oracle::stream::{Rng, templates};

fn compare(sail: &mut SailDecoder, words: impl IntoIterator<Item = u32>) -> (usize, Vec<String>) {
    let mut checked = 0;
    let mut differences = Vec::new();
    for word in words {
        let value = sail.decode(word);
        let want = expected(&value);
        let got = decode::decode(word as u16, (word >> 16) as u16);
        checked += 1;
        let agrees = match &want {
            None => got.mnemonic == Mnemonic::Illegal,
            Some(want) => *want == got,
        };
        if !agrees && differences.len() < 40 {
            differences.push(format!(
                "{word:#010x}: core {got:?}\n    want {want:?}\n    sail {value:?}"
            ));
        }
    }
    (checked, differences)
}

/// The operand fields of a 32-bit word: rd, rs1, rs2 and the immediate.
const OPERANDS: u32 = 0xffff_ff80;

pub fn fixed_set() -> Vec<u32> {
    let mut rng = Rng::new(0x6b2b);
    let mut words = Vec::new();
    for &template in templates().values() {
        words.push(template);
        words.push(template | OPERANDS);
        for field in [
            0x0000_0f80u32,
            0x000f_8000,
            0x01f0_0000,
            0xfe00_0000,
            0x8000_0000,
        ] {
            words.push(template | field);
        }
        for _ in 0..4 {
            words.push(template | (rng.next_u64() as u32 & OPERANDS));
        }
    }
    for opcode in 0..32u32 {
        for funct3 in 0..8u32 {
            for funct7 in [0u32, 1, 0x20, 0x7f, rng.below(128) as u32] {
                let rs2 = rng.below(32) as u32;
                words.push(
                    (funct7 << 25)
                        | (rs2 << 20)
                        | (rng.below(32) as u32) << 15
                        | (funct3 << 12)
                        | (rng.below(32) as u32) << 7
                        | (opcode << 2)
                        | 3,
                );
            }
        }
    }
    for _ in 0..1000 {
        words.push(rng.next_u64() as u32 | 3);
    }
    words.sort();
    words.dedup();
    words
}

#[test]
fn every_16_bit_word_agrees_with_the_sail_decoder() {
    let mut sail = SailDecoder::new();
    let (checked, differences) = compare(&mut sail, (0..=0xffffu32).filter(|w| w & 3 != 3));
    assert_eq!(checked, 49152);
    assert!(
        differences.is_empty(),
        "{} differences:\n{}",
        differences.len(),
        differences.join("\n")
    );
}

#[test]
fn the_fixed_32_bit_set_agrees_with_the_sail_decoder() {
    let mut sail = SailDecoder::new();
    let words = fixed_set();
    let (checked, differences) = compare(&mut sail, words.iter().copied());
    eprintln!("{checked} 32-bit words");
    assert!(
        differences.is_empty(),
        "{} differences:\n{}",
        differences.len(),
        differences.join("\n")
    );
}
