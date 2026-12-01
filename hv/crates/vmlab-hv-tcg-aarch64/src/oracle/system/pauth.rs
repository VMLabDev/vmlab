//! The streams of the lockstep group `pauth` (card Y13 of
//! phase-aarch64-v8x): the streams of system instructions of card C6 with
//! the PAC instructions among them, against QEMU's `max` with
//! `pauth-qarma5=on` (`Lead::MaxPauth`).
//!
//! A random word of a PAC class signs or checks what a register holds, and
//! a check of a random value fails: on this CPU (FPAC) that is the exception
//! of class 0x1C, which the handler of the vector table skips. So the
//! stream also signs a value and checks it again, with the same key and
//! modifier most of the time: the branches, the returns and the loads that
//! authenticate go to a signed target ahead in the image, or to the
//! exception where the stream changed the key or the modifier. The stream
//! writes the five keys, the enable bits of SCTLR_EL1 and the sizes of the
//! halves and TBID in TCR_EL1, inside what the model has: a size of 16 to
//! 39 (no FEAT_TTST, no FEAT_LVA), with TBI and TBID, which decide the
//! code field.

use super::super::asm::{self, reg};
use super::super::stream::{Generator, records_for};
use super::{TABLE_BYTES, vector_table};
use crate::generated::decode::FormatClass;

/// The rows of the keys: APIAKeyLo_EL1 to APGAKeyHi_EL1.
const KEYS: [u16; 10] = [
    0xc108, 0xc109, 0xc10a, 0xc10b, 0xc110, 0xc111, 0xc112, 0xc113, 0xc118, 0xc119,
];

/// SCTLR_EL1 after the reset, and the four enable bits.
const SCTLR_RESET: u64 = 0x00c5_0838;
const ENABLES: [u64; 4] = [1 << 31, 1 << 30, 1 << 27, 1 << 13];

/// The classes that the group counts: the eight of the set and the hint
/// forms in `SystemNoOperands`.
pub fn formats() -> Vec<FormatClass> {
    let mut formats = crate::lift::pauth::PAUTH_FORMATS.to_vec();
    formats.push(FormatClass::SystemNoOperands);
    formats
}

/// `PACIA` and the rest by opcode (0 to 3 sign with IA, IB, DA, DB, 4 to 7
/// check, 8 to 15 the zero forms), `Xd`, `Xn|SP`.
fn data_processing(opcode: u32, rn: u32, rd: u32) -> u32 {
    0xdac1_0000 | opcode << 10 | rn << 5 | rd
}

/// A register for a pointer or a modifier: not X16 and X17, which the
/// handlers and the masked writes use.
fn any_register(generator: &mut Generator) -> u32 {
    loop {
        let n = generator.rng.below(31) as u32;
        if n != 16 && n != 17 {
            return n;
        }
    }
}

impl Generator {
    fn next_at(base: u64, words: &[u32]) -> u64 {
        base + 4 * words.len() as u64
    }

    /// A write of one key, of the enable bits, or of TCR_EL1.
    fn pauth_control(&mut self, words: &mut Vec<u32>) {
        let (encoding, value) = match self.rng.below(10) {
            0..=4 => (
                KEYS[self.rng.below(KEYS.len() as u64) as usize],
                match self.rng.below(6) {
                    0 => 0,
                    1 => u64::MAX,
                    _ => self.rng.next_u64(),
                },
            ),
            5..=7 => {
                let mut value = SCTLR_RESET;
                for enable in ENABLES {
                    if self.rng.chance(3, 4) {
                        value |= enable;
                    }
                }
                (reg::SCTLR_EL1, value)
            }
            _ => {
                let t0sz = 16 + self.rng.below(24);
                let t1sz = 16 + self.rng.below(24);
                let tbi = self.rng.below(4) << 37;
                let tbid = self.rng.below(4) << 51;
                (reg::TCR_EL1, t0sz | t1sz << 16 | tbi | tbid)
            }
        };
        words.extend(asm::load(16, value));
        self.write(words, encoding, 16);
    }

    /// Sign a value and check it again: most of the time with the same key
    /// and modifier, which checks, else with another, which takes the
    /// exception.
    fn pauth_pair(&mut self, words: &mut Vec<u32>) {
        let key = self.rng.below(4) as u32;
        let rd = any_register(self);
        let zero = self.rng.chance(1, 4);
        let rn = if self.rng.chance(1, 8) {
            31
        } else {
            any_register(self)
        };
        let sign = if zero {
            data_processing(8 + key, 31, rd)
        } else {
            data_processing(key, rn, rd)
        };
        words.push(sign);
        let wrong = self.rng.chance(1, 5);
        let check_key = if wrong && self.rng.chance(1, 2) {
            key ^ 1
        } else {
            key
        };
        if wrong && check_key == key && !zero && rn != 31 {
            words.push(asm::add(rn, rn, 1));
        }
        words.push(if zero {
            data_processing(12 + check_key, 31, rd)
        } else {
            data_processing(4 + check_key, rn, rd)
        });
        // Sometimes a strip of what the check left.
        if self.rng.chance(1, 4) {
            let data = u32::from(key >= 2);
            words.push(0xdac1_43e0 | data << 10 | rd);
        }
    }

    /// A branch, a call or a return that authenticates, to a signed target
    /// a few instructions ahead.
    fn pauth_branch(&mut self, base: u64, words: &mut Vec<u32>) {
        let key_b = self.rng.below(2) as u32;
        let ahead = 1 + self.rng.below(4);
        let wrong = self.rng.chance(1, 5);
        let sign_key = key_b ^ u32::from(wrong);
        match self.rng.below(3) {
            // BRAA, BRAB, BLRAA, BLRAB: Xn with Xm|SP.
            0 => {
                let rn = any_register(self);
                let rm = if self.rng.chance(1, 6) {
                    31
                } else {
                    loop {
                        let rm = any_register(self);
                        if rm != rn {
                            break rm;
                        }
                    }
                };
                let at = Self::next_at(base, words);
                let target = at + 4 * (2 + ahead);
                words.push(self.adr(rn, at, target).unwrap_or(asm::NOP));
                words.push(data_processing(sign_key, rm, rn));
                let link = u32::from(self.rng.chance(1, 2)) << 21;
                words.push(0xd71f_0800 | link | key_b << 10 | rn << 5 | rm);
            }
            // BRAAZ to BLRABZ: Xn with a zero modifier.
            1 => {
                let rn = any_register(self);
                let at = Self::next_at(base, words);
                let target = at + 4 * (2 + ahead);
                words.push(self.adr(rn, at, target).unwrap_or(asm::NOP));
                words.push(data_processing(8 + sign_key, 31, rn));
                let link = u32::from(self.rng.chance(1, 2)) << 21;
                words.push(0xd61f_081f | link | key_b << 10 | rn << 5);
            }
            // RETAA and RETAB: X30 with SP, signed with PACIA X30, SP or
            // with the hint PACIASP.
            _ => {
                let at = Self::next_at(base, words);
                let target = at + 4 * (2 + ahead);
                words.push(self.adr(30, at, target).unwrap_or(asm::NOP));
                words.push(if self.rng.chance(1, 2) {
                    data_processing(sign_key, 31, 30)
                } else {
                    // PACIASP or PACIBSP.
                    0xd503_233f | sign_key << 6
                });
                words.push(0xd65f_0bff | key_b << 10);
            }
        }
        for _ in 1..ahead {
            words.push(asm::NOP);
        }
    }

    /// `LDRAA` or `LDRAB` of a signed pointer into the image.
    fn pauth_load(&mut self, base: u64, words: &mut Vec<u32>, image: (u64, u64)) {
        let key_b = self.rng.below(2) as u32;
        let wrong = self.rng.chance(1, 6);
        let rn = loop {
            let rn = any_register(self);
            if rn != 30 {
                break rn;
            }
        };
        let rt = any_register(self);
        // Eight bytes in the image, and an offset of -512 to 511 units.
        let data = image.0 + 8 * self.rng.below(image.1 / 8);
        let offset = self.rng.below(1024) as i64 - 512;
        let pointer = data.wrapping_sub((offset * 8) as u64);
        let at = Self::next_at(base, words);
        let Some(adr) = self.adr(rn, at, pointer) else {
            return;
        };
        words.push(adr);
        // PACDZA or PACDZB.
        words.push(data_processing(10 + (key_b ^ u32::from(wrong)), 31, rn));
        let s = (offset as u32 >> 9) & 1;
        let imm9 = offset as u32 & 0x1ff;
        let writeback = u32::from(self.rng.chance(1, 2) && rt != rn) << 11;
        words.push(0xf820_0400 | key_b << 23 | s << 22 | imm9 << 12 | writeback | rn << 5 | rt);
    }

    /// `ERETAA` or `ERETAB` to a saved state that the stream makes, at the
    /// instruction after it, signed with SP.
    fn pauth_return(&mut self, base: u64, words: &mut Vec<u32>) {
        let key_b = self.rng.below(2) as u32;
        let wrong = self.rng.chance(1, 5);
        let saved = super::spsr(&mut self.rng);
        words.extend(asm::load(16, saved));
        self.write(words, reg::SPSR_EL1, 16);
        let at = Self::next_at(base, words);
        let target = at + 16;
        words.push(self.adr(16, at, target).unwrap_or(asm::NOP));
        words.push(data_processing(key_b ^ u32::from(wrong), 31, 16));
        words.push(asm::msr(reg::ELR_EL1, 16));
        words.push(0xd69f_0bff | key_b << 10);
    }

    /// One item of a stream of the group `pauth`.
    fn pauth_item(&mut self, words: &mut Vec<u32>, base: u64, image: (u64, u64)) {
        let at = Self::next_at(base, words);
        match self.rng.below(100) {
            0..=9 => self.pauth_control(words),
            10..=29 => {
                let formats = &crate::lift::pauth::PAUTH_FORMATS[..4];
                let format = formats[self.rng.below(4) as usize];
                let records = records_for(format, self.features);
                let record = records[self.rng.below(records.len() as u64) as usize];
                words.push(self.instruction(record, at, image).0);
            }
            30..=44 => self.pauth_pair(words),
            45..=59 => self.pauth_branch(base, words),
            60..=69 => self.pauth_load(base, words, image),
            70..=74 => self.pauth_return(base, words),
            // The hint forms.
            75..=84 => {
                let hint = [7, 8, 10, 12, 14, 24, 25, 26, 27, 28, 29, 30, 31]
                    [self.rng.below(13) as usize];
                words.push(0xd503_201f | hint << 5);
            }
            _ => self.system_item(words, at, base, image),
        }
    }

    /// An image for a round of the group `pauth` at `base`, as
    /// `system_image` makes one for the group `system`.
    pub fn pauth_image(&mut self, base: u64, count: usize) -> Vec<u32> {
        let exit_spsr = [0x3c5, 0x3c4, 0x005, 0x145][self.rng.below(4) as usize];
        let mut words = vector_table(exit_spsr);
        let start = words.len();
        words.extend(asm::load(16, base));
        words.push(asm::msr(reg::VBAR_EL1, 16));
        // The keys and the enable bits first, so that most of the stream
        // runs with codes.
        for _ in 0..4 {
            self.pauth_control(&mut words);
        }
        let first = base + 4 * words.len() as u64;
        let image = (first, 4 * count as u64);
        while words.len() - start < count {
            self.pauth_item(&mut words, base, image);
        }
        words.push(asm::NOP);
        words.push(asm::b(0));
        debug_assert!(TABLE_BYTES as usize <= 4 * start);
        words
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generated::decode::decode_for;
    use crate::oracle::lead::Lead;

    #[test]
    fn a_stream_of_the_group_holds_every_class_of_the_set() {
        let mut generator = Generator::new(3);
        generator.lead = Lead::MaxPauth;
        generator.features = Lead::MaxPauth.model().features;
        let words = generator.pauth_image(0x4200_0000, 20_000);
        for format in formats() {
            let count = words
                .iter()
                .filter(|word| {
                    decode_for(**word, generator.features)
                        .is_some_and(|decoded| decoded.record.info().format == format)
                })
                .count();
            assert!(count > 50, "{} {count}", format.name());
        }
    }
}
