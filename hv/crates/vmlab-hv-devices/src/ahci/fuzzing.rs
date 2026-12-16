//! The body of the fuzz target `ahci` (card #2562, finding N2 of
//! `docs/reviews/fuzz-coverage.md`): the AHCI controller driven by a script
//! of register writes over a guest-memory image, with a disk on port 0, a
//! CD-ROM on port 1 and a read-only disk on port 2, each in a memfd.
//!
//! The input: three setup bytes, then up to
//! [`MAX_OPS`](crate::storage_fuzzing::MAX_OPS) operations of the script.
//! Setup byte 0 holds flags: bit 0 lets commands run on the worker while
//! the script goes on (without it each write waits for the controller to be
//! idle), bits 1 and 2 pick how the disks hand reads over
//! ([`ReadMode`]), bit 3 leaves the CD-ROM empty and bit 4 skips the
//! preamble (bus mastering on, AHCI enabled, each port's lists placed and
//! started). Bytes 1 and 2 pick the size of the disk and of the CD-ROM.
//!
//! `fuzz/fuzz_targets/ahci.rs` compiles this module with the controller,
//! the ATA layer and [`storage_fuzzing`](crate::storage_fuzzing) by their
//! paths. The tests run it over a seeded mutator.

use std::sync::Arc;

use crate::ahci::Ahci;
use crate::storage_fuzzing::{
    Input, Interrupts, MAX_OPS, MemDisk, ReadMode, disk_size, fill, memory,
};
use crate::{PciDevice, Resettable, Snapshot};

/// The most sectors an ATA disk on the controller may have (LBA48).
const MAX_SECTORS: u64 = (1 << 48) - 1;

fn cdrom(pick: u8, mode: ReadMode) -> Box<dyn vmlab_disk::DiskImage> {
    MemDisk::new(disk_size(pick, 2048, u64::from(u32::MAX)), true, mode)
        .with_contents(b"CD001")
        .boxed()
}

/// Run one input.
pub fn one(data: &[u8]) {
    let mut input = Input::new(data);
    let (Some(flags), Some(size), Some(cd_size)) = (input.u8(), input.u8(), input.u8()) else {
        return;
    };
    let wait = flags & 1 == 0;
    let mode = ReadMode::from_bits(flags >> 1 & 3);
    let memory = memory();
    let interrupts = Arc::new(Interrupts::default());
    let mut hba = Ahci::new("ahci-fuzz", memory.clone(), interrupts.clone(), interrupts);
    let disk = MemDisk::new(disk_size(size, 512, MAX_SECTORS), false, mode)
        .with_contents(&[0xa5; 4096])
        .boxed();
    hba.attach_disk(0, disk).expect("attach the disk");
    let media = (flags & 8 == 0).then(|| cdrom(cd_size, mode));
    hba.attach_cdrom(1, media).expect("attach the CD-ROM");
    let read_only = MemDisk::new(disk_size(size.rotate_left(3), 512, MAX_SECTORS), true, mode);
    hba.attach_disk(2, read_only.boxed())
        .expect("attach the read-only disk");

    if flags & 0x10 == 0 {
        // Memory space and bus mastering, then AHCI enable and interrupts.
        hba.config_write(1, 0, &[6]);
        hba.bar_write(5, 4, &((1u32 << 31) | 2).to_le_bytes());
        for port in 0..3u64 {
            let base = 0x100 + port * 0x80;
            let lists = 0x1000 + port * 0x1000;
            hba.bar_write(5, base, &(lists as u32).to_le_bytes());
            hba.bar_write(5, base + 8, &(lists as u32 + 0x400).to_le_bytes());
            hba.bar_write(5, base + 0x14, &u32::MAX.to_le_bytes());
            hba.bar_write(5, base + 0x18, &0x10u32.to_le_bytes());
            hba.bar_write(5, base + 0x18, &0x11u32.to_le_bytes());
        }
        hba.wait_idle();
    }

    for _ in 0..MAX_OPS {
        let Some(op) = input.u8() else { break };
        let wrote = match op % 12 {
            0 | 1 => {
                let (Some(offset), Some(pick), Some(value)) =
                    (input.u16(), input.u8(), input.u64())
                else {
                    break;
                };
                let width = Input::width(pick);
                let offset = u64::from(offset & 0xfff);
                if op % 12 == 0 {
                    hba.bar_write(5, offset, &value.to_le_bytes()[..width]);
                    true
                } else {
                    let mut bytes = [0; 8];
                    hba.bar_read(5, offset, &mut bytes[..width]);
                    false
                }
            }
            2 | 3 => {
                let (Some(offset), Some(pick), Some(value)) = (input.u8(), input.u8(), input.u32())
                else {
                    break;
                };
                let width = Input::width(pick).min(4);
                let offset = u64::from(offset % 32);
                if op % 12 == 2 {
                    hba.bar_write(4, offset, &value.to_le_bytes()[..width]);
                    true
                } else {
                    let mut bytes = [0; 4];
                    hba.bar_read(4, offset, &mut bytes[..width]);
                    false
                }
            }
            4 => {
                let (Some(reg), Some(pick), Some(value)) = (input.u8(), input.u8(), input.u32())
                else {
                    break;
                };
                let width = Input::width(pick).min(4);
                hba.config_write(
                    usize::from(reg % 64),
                    u64::from(pick >> 2 & 3),
                    &value.to_le_bytes()[..width],
                );
                true
            }
            5 => {
                let Some(reg) = input.u8() else { break };
                hba.config_read(usize::from(reg));
                false
            }
            6 => {
                let (Some(offset), Some(len)) = (input.u32(), input.u16()) else {
                    break;
                };
                fill(&memory, offset, input.up_to(usize::from(len % 4096)));
                false
            }
            7 => {
                hba.wait_idle();
                false
            }
            8 => {
                Resettable::reset(&mut hba).expect("reset");
                false
            }
            9 => {
                let saved = hba.save_state().expect("save the controller");
                hba.restore_state(&saved)
                    .expect("restore what the controller saved");
                assert_eq!(
                    hba.save_state().expect("save again"),
                    saved,
                    "a restored controller saves the same state"
                );
                false
            }
            10 => {
                let Some(pick) = input.u8() else { break };
                match pick % 3 {
                    0 => drop(hba.eject_media(1)),
                    1 => drop(hba.insert_media(1, cdrom(pick, mode))),
                    _ => drop(hba.force_eject_media(1)),
                }
                let _ = hba.media_state(usize::from(pick >> 2) % 8);
                false
            }
            _ => {
                let (Some(port), Some(pick)) = (input.u8(), input.u8()) else {
                    break;
                };
                let disk = MemDisk::new(disk_size(pick, 512, MAX_SECTORS), pick & 1 != 0, mode);
                let _ = hba.attach_disk(usize::from(port % 8), disk.boxed());
                false
            }
        };
        if wrote && wait {
            hba.wait_idle();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apple::agx::fuzzing::Mutator;
    use crate::storage_fuzzing::tests::input;

    /// A command a guest builds: IDENTIFY on port 0, then a DMA read of
    /// eight sectors into the second region, across the edge of the first.
    fn seed() -> Vec<u8> {
        let mut data = vec![0, 1, 0];
        let fill = |data: &mut Vec<u8>, at: u32, bytes: &[u8]| {
            data.push(6);
            data.extend_from_slice(&at.to_le_bytes());
            data.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
            data.extend_from_slice(bytes);
        };
        // Command header 0 of port 0: a 5-dword FIS, one PRD, table at 0x8000.
        let mut header = [0u8; 32];
        header[0] = 5;
        header[2] = 1;
        header[8..12].copy_from_slice(&0x8000u32.to_le_bytes());
        fill(&mut data, 0x1000, &header);
        // The table: a READ DMA EXT FIS of eight sectors, one PRD.
        let mut table = vec![0u8; 0x90];
        table[..4].copy_from_slice(&[0x27, 0x80, 0x25, 0]);
        table[7] = 0x40;
        table[12] = 8;
        table[0x80..0x88].copy_from_slice(&0x3_ff00u64.to_le_bytes());
        table[0x8c..0x90].copy_from_slice(&(4095u32 | 1 << 31).to_le_bytes());
        fill(&mut data, 0x8000, &table);
        // PxCI of port 0, slot 0.
        data.push(0);
        data.extend_from_slice(&0x138u16.to_le_bytes());
        data.push(2);
        data.extend_from_slice(&1u64.to_le_bytes());
        // A snapshot round trip and a reset.
        data.extend_from_slice(&[9, 8]);
        data
    }

    #[test]
    fn the_seed_reads_through_a_command() {
        one(&seed());
    }

    /// The merge bar's fuzzing of the controller: a fixed count of mutated
    /// scripts, with no wall-clock limit.
    #[test]
    fn the_controller_takes_mutated_scripts_without_a_panic() {
        let mut mutator = Mutator::new(0x2562);
        let seed = seed();
        for round in 0..300 {
            let mut data = if round % 2 == 0 {
                seed.clone()
            } else {
                input(&mut mutator, 3)
            };
            let len = 16 + (mutator.step() % 256) as usize;
            let tail = input(&mut mutator, len);
            if round % 3 == 0 {
                // Overwrite part of the seed, the command words most often.
                data = seed.clone();
                let at = 3 + (mutator.step() as usize % (data.len() - 3));
                for (i, byte) in tail.iter().take(8).enumerate() {
                    if let Some(slot) = data.get_mut(at + i) {
                        *slot = *byte;
                    }
                }
            } else {
                data.extend_from_slice(&tail);
            }
            one(&data);
        }
    }
}
