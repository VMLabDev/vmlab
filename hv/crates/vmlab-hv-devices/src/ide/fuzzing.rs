//! The body of the fuzz target `ide` (card #2562, finding N2 of
//! `docs/reviews/fuzz-coverage.md`): the PIIX3 IDE function driven by a
//! script of task-file, control and bus-master writes over a guest-memory
//! image. The primary channel has a disk as master and a CD-ROM as slave,
//! the secondary a read-only disk as master and an empty CD-ROM as slave,
//! each in a memfd.
//!
//! The input: three setup bytes, then up to
//! [`MAX_OPS`](crate::storage_fuzzing::MAX_OPS) operations of the script.
//! Setup byte 0 holds flags: bits 0 and 1 pick how the disks hand reads
//! over ([`ReadMode`]), bit 2 leaves the primary CD-ROM empty and bit 3
//! skips the preamble (I/O space and bus mastering on, both channels
//! decoded). Bytes 1 and 2 pick the size of the disk and of the CD-ROM.
//!
//! `fuzz/fuzz_targets/ide.rs` compiles this module with the controller, the
//! ATA layer and [`storage_fuzzing`](crate::storage_fuzzing) by their
//! paths. The tests run it over a seeded mutator.

use std::sync::Arc;

use crate::ide::Ide;
use crate::storage_fuzzing::{
    Input, Interrupts, MAX_OPS, MemDisk, ReadMode, disk_size, fill, memory,
};
use crate::{IrqLine, PciDevice, Resettable, Snapshot};

/// The most sectors an ATA disk on the controller may have (LBA48).
const MAX_SECTORS: u64 = (1 << 48) - 1;

/// The most 16-bit words one data-port burst moves: a sector and a half,
/// so a burst can end inside a sector.
const MAX_BURST: usize = 384;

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
    let mode = ReadMode::from_bits(flags & 3);
    let memory = memory();
    let lines: [Arc<dyn IrqLine>; 2] = [
        Arc::new(Interrupts::default()),
        Arc::new(Interrupts::default()),
    ];
    let mut ide = Ide::new("ide-fuzz", memory.clone(), lines);
    let disk = MemDisk::new(disk_size(size, 512, MAX_SECTORS), false, mode)
        .with_contents(&[0xa5; 4096])
        .boxed();
    ide.attach_disk(0, 0, disk).expect("attach the disk");
    let media = (flags & 4 == 0).then(|| cdrom(cd_size, mode));
    ide.attach_cdrom(0, 1, media).expect("attach the CD-ROM");
    let read_only = MemDisk::new(disk_size(size.rotate_left(3), 512, MAX_SECTORS), true, mode);
    ide.attach_disk(1, 0, read_only.boxed())
        .expect("attach the read-only disk");
    ide.attach_cdrom(1, 1, None)
        .expect("attach the empty CD-ROM");

    if flags & 8 == 0 {
        ide.config_write(1, 0, &[5]);
        ide.config_write(0x40 / 4, 0, &[0, 0x80, 0, 0x80]);
    }

    for _ in 0..MAX_OPS {
        let Some(op) = input.u8() else { break };
        let channel = usize::from(op >> 7);
        match op % 14 {
            0 => {
                let (Some(offset), Some(value)) = (input.u8(), input.u8()) else {
                    break;
                };
                ide.write_taskfile(channel, u64::from(offset % 8), &[value]);
            }
            1 => {
                let Some(pick) = input.u8() else { break };
                let mut bytes = [0; 4];
                let width = Input::width(pick).min(4);
                ide.read_taskfile(channel, u64::from(pick >> 2 & 7), &mut bytes[..width]);
            }
            2 => {
                // A burst of data-port writes, in words or dwords.
                let (Some(pick), Some(count)) = (input.u8(), input.u16()) else {
                    break;
                };
                let width = if pick & 1 == 0 { 2 } else { 4 };
                let bytes = input.up_to(usize::from(count) % MAX_BURST * 2);
                for chunk in bytes.chunks(width) {
                    ide.write_taskfile(channel, 0, chunk);
                }
            }
            3 => {
                let (Some(pick), Some(count)) = (input.u8(), input.u16()) else {
                    break;
                };
                let width = if pick & 1 == 0 { 2 } else { 4 };
                let mut bytes = [0; 4];
                for _ in 0..usize::from(count) % MAX_BURST {
                    ide.read_taskfile(channel, 0, &mut bytes[..width]);
                }
            }
            4 => {
                let Some(value) = input.u8() else { break };
                ide.write_control(channel, &[value]);
            }
            5 => {
                let mut byte = [0];
                ide.read_control(channel, &mut byte);
            }
            6 => {
                let (Some(offset), Some(pick), Some(value)) = (input.u8(), input.u8(), input.u32())
                else {
                    break;
                };
                let width = Input::width(pick).min(4);
                ide.bar_write(4, u64::from(offset % 16), &value.to_le_bytes()[..width]);
            }
            7 => {
                let (Some(offset), Some(pick)) = (input.u8(), input.u8()) else {
                    break;
                };
                let mut bytes = [0; 4];
                let width = Input::width(pick).min(4);
                ide.bar_read(4, u64::from(offset % 16), &mut bytes[..width]);
            }
            8 => {
                let (Some(reg), Some(pick), Some(value)) = (input.u8(), input.u8(), input.u32())
                else {
                    break;
                };
                let width = Input::width(pick).min(4);
                ide.config_write(
                    usize::from(reg % 64),
                    u64::from(pick >> 2 & 3),
                    &value.to_le_bytes()[..width],
                );
            }
            9 => {
                let Some(reg) = input.u8() else { break };
                ide.config_read(usize::from(reg));
            }
            10 => {
                let (Some(offset), Some(len)) = (input.u32(), input.u16()) else {
                    break;
                };
                fill(&memory, offset, input.up_to(usize::from(len % 4096)));
            }
            11 => Resettable::reset(&mut ide).expect("reset"),
            12 => {
                let saved = ide.save_state().expect("save the controller");
                if let Err(error) = ide.restore_state(&saved) {
                    panic!(
                        "restore what the controller saved: {error}: {}",
                        String::from_utf8_lossy(&saved)
                    );
                }
                assert_eq!(
                    ide.save_state().expect("save again"),
                    saved,
                    "a restored controller saves the same state"
                );
            }
            _ => {
                let Some(pick) = input.u8() else { break };
                match pick % 3 {
                    0 => drop(ide.eject_media(channel, 1)),
                    1 => drop(ide.insert_media(channel, 1, cdrom(pick, mode))),
                    _ => drop(ide.force_eject_media(channel, 1)),
                }
                let _ = ide.media_state(channel, usize::from(pick >> 7));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apple::agx::fuzzing::Mutator;
    use crate::storage_fuzzing::tests::input;

    /// What a guest does: READ SECTORS of one sector by PIO, its data read
    /// out, then READ DMA of eight sectors through a PRD table at 0x9000.
    fn seed() -> Vec<u8> {
        let mut data = vec![0, 1, 0];
        for (offset, value) in [(2u8, 1u8), (3, 0), (4, 0), (5, 0), (6, 0xe0), (7, 0x20)] {
            data.extend_from_slice(&[0, offset, value]);
        }
        data.extend_from_slice(&[3, 0]);
        data.extend_from_slice(&256u16.to_le_bytes());
        // The PRD table: 4096 bytes at 0x3f800, across the regions' edge.
        let mut prd = [0u8; 8];
        prd[..4].copy_from_slice(&0x3_f800u32.to_le_bytes());
        prd[4..6].copy_from_slice(&4096u16.to_le_bytes());
        prd[7] = 0x80;
        data.push(10);
        data.extend_from_slice(&0x9000u32.to_le_bytes());
        data.extend_from_slice(&8u16.to_le_bytes());
        data.extend_from_slice(&prd);
        data.extend_from_slice(&[6, 4, 2]);
        data.extend_from_slice(&0x9000u32.to_le_bytes());
        for (offset, value) in [(2u8, 8u8), (6, 0xe0), (7, 0xc8)] {
            data.extend_from_slice(&[0, offset, value]);
        }
        // Start the engine (to memory), then a snapshot round trip.
        data.extend_from_slice(&[6, 0, 0]);
        data.extend_from_slice(&9u32.to_le_bytes());
        data.push(12);
        data
    }

    #[test]
    fn the_seed_reads_by_pio_and_by_dma() {
        one(&seed());
    }

    /// The merge bar's fuzzing of the controller: a fixed count of mutated
    /// scripts, with no wall-clock limit.
    #[test]
    fn the_controller_takes_mutated_scripts_without_a_panic() {
        let mut mutator = Mutator::new(0x2563);
        let seed = seed();
        for round in 0..400 {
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
