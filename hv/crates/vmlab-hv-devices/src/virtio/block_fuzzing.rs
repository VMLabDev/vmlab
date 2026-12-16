//! The body of the fuzz target `virtio_blk` (card #2562, finding N2 of
//! `docs/reviews/fuzz-coverage.md`): the virtio-blk device driven by a
//! script of what its transport hands it (features, configuration reads,
//! queue setup, activation, kicks, resets and snapshots) over a
//! guest-memory image, with its disk in a memfd. The descriptor chains,
//! indirect tables, request headers and discard ranges are the guest
//! memory the script writes.
//!
//! The script activates queues as the virtio-pci transport does
//! (`virtio/pci.rs`, `activate`): an enabled queue needs a power-of-two
//! size and a layout that `Queue::is_valid` accepts, else nothing is
//! activated. A kick reaches an active device only, on a queue it has.
//!
//! The input: two setup bytes, then up to
//! [`MAX_OPS`](crate::storage_fuzzing::MAX_OPS) operations of the script.
//! Setup byte 0 holds flags: bits 0 and 1 pick how the disk hands reads
//! over ([`ReadMode`]), bit 2 makes the disk read-only, bit 3 gives the
//! device a queue wake as the worker does (requests are taken one by one,
//! a flush apart), bits 4 and 5 are the queue count less one, and bit 6
//! skips the preamble (every feature acknowledged, queue 0 set up at
//! 0x1000, 0x2000 and 0x3000 with 16 entries, the device activated). Byte 1
//! picks the size of the disk.
//!
//! `fuzz/fuzz_targets/virtio_blk.rs` compiles this module with the device,
//! the ring helpers and [`storage_fuzzing`](crate::storage_fuzzing) by
//! their paths. The tests run it over a seeded mutator.

use std::sync::Arc;

use parking_lot::Mutex;
use virtio_queue::{Queue, QueueT};

use crate::storage_fuzzing::{
    Input, Interrupts, MAX_OPS, MemDisk, ReadMode, disk_size, fill, memory,
};
use crate::virtio::block::Block;
use crate::{Snapshot, VirtioDevice, VirtioInterrupt};

/// `VIRTIO_F_RING_EVENT_IDX`.
const F_RING_EVENT_IDX: u64 = 1 << 29;

/// The most sectors the script's disk has: far past any real disk, short
/// of the largest file a memfd may be.
const MAX_SECTORS: u64 = 1 << 52;

/// What the driver wrote for one queue.
#[derive(Clone, Copy, Default)]
struct QueueConfig {
    enabled: bool,
    size: u16,
    desc: u64,
    avail: u64,
    used: u64,
}

/// The queues as the transport builds them at DRIVER_OK, or `None` where
/// the transport refuses and sets DEVICE_NEEDS_RESET instead.
fn queues(
    block: &Block,
    configs: &[QueueConfig],
    negotiated: u64,
    memory: &crate::GuestMemory,
) -> Option<Vec<Queue>> {
    let mut queues = Vec::with_capacity(configs.len());
    for (config, &max) in configs.iter().zip(block.queue_max_sizes()) {
        let mut queue = Queue::new(max).ok()?;
        if config.enabled {
            if config.size == 0 || !config.size.is_power_of_two() {
                return None;
            }
            queue.set_size(config.size);
            queue
                .set_desc_table_address(Some(config.desc as u32), Some((config.desc >> 32) as u32));
            queue.set_avail_ring_address(
                Some(config.avail as u32),
                Some((config.avail >> 32) as u32),
            );
            queue.set_used_ring_address(Some(config.used as u32), Some((config.used >> 32) as u32));
            queue.set_event_idx(negotiated & F_RING_EVENT_IDX != 0);
            queue.set_ready(true);
            if !queue.is_valid(memory) {
                return None;
            }
        }
        queues.push(queue);
    }
    Some(queues)
}

/// Run one input.
pub fn one(data: &[u8]) {
    let mut input = Input::new(data);
    let (Some(flags), Some(size)) = (input.u8(), input.u8()) else {
        return;
    };
    let mode = ReadMode::from_bits(flags & 3);
    let read_only = flags & 4 != 0;
    let count = u16::from(flags >> 4 & 3) + 1;
    let disk = MemDisk::new(disk_size(size, 512, MAX_SECTORS), read_only, mode)
        .with_contents(&[0xa5; 4096]);
    let mut block = Block::new("virtio-blk-fuzz", disk.boxed())
        .with_serial("fuzz")
        .with_num_queues(count)
        .expect("a queue count the device takes");
    let kicks: Arc<Mutex<Vec<u16>>> = Arc::default();
    if flags & 8 != 0 {
        let kicks = kicks.clone();
        block.set_queue_wake(Arc::new(move |queue| kicks.lock().push(queue)));
    }
    let memory = memory();
    let interrupt: Arc<dyn VirtioInterrupt> = Arc::new(Interrupts::default());
    let mut configs = vec![QueueConfig::default(); usize::from(count)];
    let mut negotiated = 0;
    let mut active = false;

    if flags & 0x40 == 0 {
        negotiated = block.features();
        block.ack_features(negotiated);
        configs[0] = QueueConfig {
            enabled: true,
            size: 16,
            desc: 0x1000,
            avail: 0x2000,
            used: 0x3000,
        };
        if let Some(queues) = queues(&block, &configs, negotiated, &memory) {
            active = block
                .activate(memory.clone(), interrupt.clone(), queues)
                .is_ok();
        }
    }

    for _ in 0..MAX_OPS {
        let Some(op) = input.u8() else { break };
        match op % 10 {
            0 => {
                let Some(features) = input.u64() else { break };
                if !active {
                    negotiated = features & block.features();
                    block.ack_features(features);
                }
            }
            1 => {
                let Some(pick) = input.u8() else { break };
                let mut bytes = [0; 8];
                block.read_config(u64::from(pick >> 2), &mut bytes[..Input::width(pick)]);
            }
            2 => {
                let (Some(pick), Some(value)) = (input.u8(), input.u64()) else {
                    break;
                };
                block.write_config(
                    u64::from(pick >> 2),
                    &value.to_le_bytes()[..Input::width(pick)],
                );
            }
            3 => {
                let (Some(index), Some(size), Some(desc), Some(avail), Some(used)) = (
                    input.u8(),
                    input.u16(),
                    input.u32(),
                    input.u32(),
                    input.u32(),
                ) else {
                    break;
                };
                // The high half of an address, sometimes: past guest memory.
                let high = |at: u32| u64::from(at) | if index & 0x80 != 0 { 1 << 40 } else { 0 };
                let at = usize::from(index) % configs.len();
                if !active {
                    configs[at] = QueueConfig {
                        enabled: index & 0x40 == 0,
                        size,
                        desc: high(desc),
                        avail: u64::from(avail),
                        used: u64::from(used),
                    };
                }
            }
            4 => {
                if !active && let Some(queues) = queues(&block, &configs, negotiated, &memory) {
                    active = block
                        .activate(memory.clone(), interrupt.clone(), queues)
                        .is_ok();
                }
            }
            5 => {
                let Some(index) = input.u8() else { break };
                if active {
                    block.queue_notify(u16::from(index) % count);
                }
            }
            6 => {
                block.reset();
                assert!(block.reset_settled(), "a reset ends every use of memory");
                active = false;
                negotiated = 0;
                configs.fill(QueueConfig::default());
            }
            7 => {
                let (Some(offset), Some(len)) = (input.u32(), input.u16()) else {
                    break;
                };
                fill(&memory, offset, input.up_to(usize::from(len % 4096)));
            }
            8 => {
                Snapshot::quiesce(&mut block);
                let saved = block.save_state().expect("save the device");
                block
                    .restore_state(&saved)
                    .expect("restore what the device saved");
                assert_eq!(
                    block.save_state().expect("save again"),
                    saved,
                    "a restored device saves the same state"
                );
            }
            _ => {
                // The kicks the device gave itself, as its worker serves them.
                let pending = std::mem::take(&mut *kicks.lock());
                for queue in pending {
                    if active {
                        block.queue_notify(queue);
                    }
                }
            }
        }
    }
    block.reset();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apple::agx::fuzzing::Mutator;
    use crate::storage_fuzzing::tests::input;

    /// A driver's requests on queue 0 of the preamble: a read of eight
    /// sectors into two descriptors that cross the edge of the first
    /// region, then a write through an indirect table, then a flush.
    fn seed() -> Vec<u8> {
        let mut data = vec![0, 1];
        let fill = |data: &mut Vec<u8>, at: u32, bytes: &[u8]| {
            data.push(7);
            data.extend_from_slice(&at.to_le_bytes());
            data.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
            data.extend_from_slice(bytes);
        };
        let desc = |addr: u64, len: u32, flags: u16, next: u16| {
            let mut d = [0u8; 16];
            d[..8].copy_from_slice(&addr.to_le_bytes());
            d[8..12].copy_from_slice(&len.to_le_bytes());
            d[12..14].copy_from_slice(&flags.to_le_bytes());
            d[14..16].copy_from_slice(&next.to_le_bytes());
            d
        };
        // Headers: IN at sector 1, OUT at sector 2, FLUSH.
        let header = |kind: u32, sector: u64| {
            let mut h = [0u8; 16];
            h[..4].copy_from_slice(&kind.to_le_bytes());
            h[8..].copy_from_slice(&sector.to_le_bytes());
            h
        };
        fill(&mut data, 0x5000, &header(0, 1));
        fill(&mut data, 0x5010, &header(1, 2));
        fill(&mut data, 0x5020, &header(4, 0));
        let mut table = Vec::new();
        // Chain 0 (descriptors 0 to 3): header, two buffers, status.
        table.extend_from_slice(&desc(0x5000, 16, 1, 1));
        table.extend_from_slice(&desc(0x3_f000, 0x1000, 3, 2));
        table.extend_from_slice(&desc(0x4_0000, 0x3000, 3, 3));
        table.extend_from_slice(&desc(0x5100, 1, 2, 0));
        // Chain 1 (descriptor 4): an indirect table at 0x6000.
        table.extend_from_slice(&desc(0x6000, 48, 4, 0));
        // Chain 2 (descriptors 5 and 6): a flush and its status.
        table.extend_from_slice(&desc(0x5020, 16, 1, 6));
        table.extend_from_slice(&desc(0x5102, 1, 2, 0));
        fill(&mut data, 0x1000, &table);
        let mut indirect = Vec::new();
        indirect.extend_from_slice(&desc(0x5010, 16, 1, 1));
        indirect.extend_from_slice(&desc(0x7000, 512, 1, 2));
        indirect.extend_from_slice(&desc(0x5101, 1, 2, 0));
        fill(&mut data, 0x6000, &indirect);
        // The available ring: heads 0, 4 and 5, its index 3.
        fill(&mut data, 0x2000, &[0, 0, 3, 0, 0, 0, 4, 0, 5, 0]);
        // Kick queue 0, serve the device's own kicks, take a snapshot.
        data.extend_from_slice(&[5, 0, 9, 8]);
        data
    }

    #[test]
    fn the_seed_serves_its_requests() {
        one(&seed());
        // The same with the worker's queue wake.
        let mut woken = seed();
        woken[0] = 8;
        one(&woken);
    }

    /// The merge bar's fuzzing of the device: a fixed count of mutated
    /// scripts, with no wall-clock limit.
    #[test]
    fn the_device_takes_mutated_scripts_without_a_panic() {
        let mut mutator = Mutator::new(0x2564);
        let seed = seed();
        for round in 0..400 {
            let mut data = if round % 2 == 0 {
                seed.clone()
            } else {
                input(&mut mutator, 2)
            };
            let len = 16 + (mutator.step() % 256) as usize;
            let tail = input(&mut mutator, len);
            if round % 3 == 0 {
                // Overwrite part of the seed, the command words most often.
                data = seed.clone();
                let at = 2 + (mutator.step() as usize % (data.len() - 2));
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
