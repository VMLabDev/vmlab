//! Run the operations of AMX on made-up data and print a hash of the
//! registers for each, to compare with a real M1: the same lines come from
//! `hv/scripts/amx-compare.c` there (card #2974).
//!
//! Usage: `amx_compare [OPERATION FLAVOUR]`.

use vmlab_hv_tcg_aarch64::amx::{Amx, File, Transfer, data};

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        // splitmix64
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let z = self.0;
        let z = (z ^ z >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (z ^ z >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ z >> 31
    }

    fn shaped(&mut self, flavour: u64) -> u64 {
        const SPECIAL: [u32; 16] = [
            0,
            0x8000_0000,
            0x7f80_0000,
            0xff80_0000,
            0x7fc0_0000,
            1,
            0x8000_0001,
            0x007f_ffff,
            0x0080_0000,
            0x7f7f_ffff,
            0x3f80_0000,
            0x7f80_0001,
            0xffc1_2345,
            0x7c00_7c00,
            0x7e00_fc00,
            0x0001_0001,
        ];
        let r = self.next();
        match flavour {
            1 => (0..64).step_by(32).fold(0, |out, at| {
                let h = r >> at & 0xffff_ffff;
                out | (h & 0x807f_ffff | (126 + (h >> 23 & 3)) << 23) << at
            }),
            2 => (0..64).step_by(16).fold(0, |out, at| {
                let h = r >> at & 0xffff;
                out | (h & 0x83ff | (14 + (h >> 10 & 3)) << 10) << at
            }),
            3 => r & 0x800f_ffff_ffff_ffff | (1022 + (r >> 52 & 3)) << 52,
            4 => {
                u64::from(SPECIAL[(r & 15) as usize])
                    | u64::from(SPECIAL[(r >> 32 & 15) as usize]) << 32
            }
            _ => r,
        }
    }

    fn fill(&mut self, bytes: &mut [u8], flavour: u64) {
        for word in bytes.as_chunks_mut::<8>().0 {
            word.copy_from_slice(&self.shaped(flavour).to_le_bytes());
        }
    }

    fn operand(&mut self, operation: u8) -> u64 {
        let (mut r, s) = (self.next(), self.next());
        if operation < 8 {
            let pair = r >> 62 & 1 == 1 && operation < 6;
            let offset = r & if pair { 0x80 } else { 0xff };
            return r & 0xff << 56 | offset;
        }
        if (18..=21).contains(&operation) && s & 3 != 0 {
            r &= !(0xf << 54);
            if r >> 53 & 1 == 0 {
                r = r & !(0x3f << 47) | ((s >> 8) % 13) << 47;
            }
        }
        r
    }
}

fn hash(start: u64, bytes: &[u8]) -> u64 {
    bytes.as_chunks::<8>().0.iter().fold(start, |h, word| {
        let word = u64::from_le_bytes(*word);
        let h = (h ^ word).wrapping_mul(0x100_0000_01b3);
        h ^ h >> 29
    })
}

fn run(file: &mut File, buffer: &mut [u8], operation: u8, operand: u64) {
    if operation >= 8 {
        return data(file, operation, operand);
    }
    let transfer = Transfer::of(operation, operand);
    let at = transfer.address as usize;
    let memory = &mut buffer[at..at + transfer.bytes];
    if transfer.write {
        transfer.store(file, memory);
    } else {
        transfer.load(file, memory);
    }
}

fn main() {
    let arguments: Vec<u64> = std::env::args()
        .skip(1)
        .filter_map(|argument| argument.parse().ok())
        .collect();
    for operation in (0..23u8).filter(|operation| *operation != 17) {
        for flavour in 0..5u64 {
            if arguments.len() == 2 && arguments != [operation.into(), flavour] {
                continue;
            }
            let mut random = Random(u64::from(operation) << 8 | flavour);
            let mut h = 0xcbf2_9ce4_8422_2325;
            for _ in 0..500 {
                let mut bytes = [0; 5120];
                let mut buffer = [0; 384];
                random.fill(&mut bytes, flavour);
                random.fill(&mut buffer, flavour);
                let mut words = vec![0, 0];
                words.extend(
                    bytes
                        .as_chunks::<8>()
                        .0
                        .iter()
                        .map(|word| u64::from_le_bytes(*word)),
                );
                let mut amx = Amx::of_words(&words).expect("a whole state");
                let file = amx.file.as_mut().expect("the registers");
                for _ in 0..8 {
                    let operand = random.operand(operation);
                    run(file, &mut buffer, operation, operand);
                }
                h = [&file.x[..], &file.y, &file.z, &buffer]
                    .iter()
                    .fold(h, |h, bytes| hash(h, bytes));
            }
            println!("op {operation} flavour {flavour} {h:016x}");
        }
    }
}
