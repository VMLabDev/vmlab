//! The body of the fuzz target `virtio_gpu` (card #2638, finding N2 of
//! `docs/reviews/fuzz-coverage.md`): the virtio-gpu device in its 2D mode
//! (no renderer) driven by a script of what its transport hands it
//! (features, configuration reads and writes, queue setup, activation,
//! kicks, resets and snapshots) over a guest-memory image. The commands,
//! their descriptor chains and the backing pages of each resource are the
//! guest memory the script writes.
//!
//! The script activates queues as the virtio-pci transport does
//! (`virtio/pci.rs`, `activate`): an enabled queue needs a power-of-two
//! size and a layout that `Queue::is_valid` accepts, else nothing is
//! activated.
//!
//! The input: one setup byte, then up to
//! [`MAX_OPS`](crate::storage_fuzzing::MAX_OPS) operations of the script.
//! Setup bit 0 skips the preamble (every feature acknowledged, the control
//! queue at 0x1000, 0x2000 and 0x3000 and the cursor queue at 0x4000,
//! 0x5000 and 0x6000, 16 entries each, the device activated). Bit 1 gives
//! the device a display sink that takes its frames, which starts its frame
//! thread.
//!
//! The oracle, beyond a panic, a sanitizer report and libFuzzer's limits:
//! a snapshot of the device restores into the device and into a fresh one,
//! and, with no display sink, both save the same bytes after it.
//!
//! `fuzz/fuzz_targets/virtio_gpu.rs` calls this body through the crate,
//! which the fuzz crate builds with `--cfg fuzzing`. The tests run it over
//! a seeded mutator.

use std::sync::Arc;

use virtio_queue::{Queue, QueueT};
use vm_memory::{Bytes, GuestAddress};

use super::{DisplaySink, Gpu, ScanoutUpdate};
use crate::storage_fuzzing::{Input, Interrupts, MAX_OPS, fill, memory};
use crate::{GuestMemory, Snapshot, VirtioDevice, VirtioInterrupt};

/// `VIRTIO_F_RING_EVENT_IDX`.
const F_RING_EVENT_IDX: u64 = 1 << 29;

/// The control queue of the preamble: its descriptor table and its
/// available ring. Op 11 puts a command there.
const CONTROL_DESC: u64 = 0x1000;
const CONTROL_AVAIL: u64 = 0x2000;
/// Where op 11 puts the request of chain `head`, and its response 2 KiB on.
const REQUESTS: u64 = 0x1_0000;

/// A display that takes every frame, as the console does.
struct Sink;

impl DisplaySink for Sink {
    fn needs_cpu(&self) -> bool {
        true
    }
    fn update(&self, _: ScanoutUpdate) {}
}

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
    gpu: &Gpu,
    configs: &[QueueConfig],
    negotiated: u64,
    memory: &GuestMemory,
) -> Option<Vec<Queue>> {
    let mut queues = Vec::with_capacity(configs.len());
    for (config, &max) in configs.iter().zip(gpu.queue_max_sizes()) {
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

/// Put `request` on the preamble's control queue as chain `head` (its
/// descriptors `2 * head` and `2 * head + 1`, a read buffer and a write
/// buffer of `response` bytes), and make it available.
fn put(memory: &GuestMemory, head: u16, request: &[u8], response: u32) {
    let head = head % 8;
    let base = REQUESTS + u64::from(head) * 0x1000;
    let _ = memory.write_slice(request, GuestAddress(base));
    let desc = |index: u16, addr: u64, len: u32, flags: u16, next: u16| {
        let mut raw = [0u8; 16];
        raw[..8].copy_from_slice(&addr.to_le_bytes());
        raw[8..12].copy_from_slice(&len.to_le_bytes());
        raw[12..14].copy_from_slice(&flags.to_le_bytes());
        raw[14..16].copy_from_slice(&next.to_le_bytes());
        let _ = memory.write_slice(&raw, GuestAddress(CONTROL_DESC + u64::from(index) * 16));
    };
    desc(2 * head, base, request.len() as u32, 1, 2 * head + 1);
    desc(2 * head + 1, base + 0x800, response, 2, 0);
    let index: u16 = memory
        .read_obj(GuestAddress(CONTROL_AVAIL + 2))
        .unwrap_or_default();
    let slot = u64::from(index % 16);
    let _ = memory.write_slice(
        &(2 * head).to_le_bytes(),
        GuestAddress(CONTROL_AVAIL + 4 + slot * 2),
    );
    let _ = memory.write_slice(
        &index.wrapping_add(1).to_le_bytes(),
        GuestAddress(CONTROL_AVAIL + 2),
    );
}

/// Run one input.
pub fn one(data: &[u8]) {
    run(data);
}

/// [`one`], with the guest memory it leaves, for the tests.
fn run(data: &[u8]) -> Option<GuestMemory> {
    let mut input = Input::new(data);
    let flags = input.u8()?;
    let memory = memory();
    let interrupt: Arc<dyn VirtioInterrupt> = Arc::new(Interrupts::default());
    let mut gpu = Gpu::new("virtio-gpu-fuzz");
    let sink = flags & 2 != 0;
    if sink {
        gpu.set_display_sink(Arc::new(Sink));
    }
    let mut configs = [QueueConfig::default(); 2];
    let mut negotiated = 0;
    let mut active = false;

    if flags & 1 == 0 {
        negotiated = gpu.features();
        gpu.ack_features(negotiated);
        configs[0] = QueueConfig {
            enabled: true,
            size: 16,
            desc: CONTROL_DESC,
            avail: CONTROL_AVAIL,
            used: 0x3000,
        };
        configs[1] = QueueConfig {
            enabled: true,
            size: 16,
            desc: 0x4000,
            avail: 0x5000,
            used: 0x6000,
        };
        if let Some(queues) = queues(&gpu, &configs, negotiated, &memory) {
            active = gpu
                .activate(memory.clone(), interrupt.clone(), queues)
                .is_ok();
        }
    }

    for _ in 0..MAX_OPS {
        let Some(op) = input.u8() else { break };
        match op % 12 {
            0 => {
                let Some(features) = input.u64() else { break };
                if !active {
                    negotiated = features & gpu.features();
                    gpu.ack_features(features);
                }
            }
            1 => {
                let Some(pick) = input.u8() else { break };
                let mut bytes = [0; 8];
                gpu.read_config(u64::from(pick >> 2), &mut bytes[..Input::width(pick)]);
            }
            2 => {
                let (Some(pick), Some(value)) = (input.u8(), input.u64()) else {
                    break;
                };
                gpu.write_config(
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
                if !active {
                    configs[usize::from(index & 1)] = QueueConfig {
                        enabled: index & 0x40 == 0,
                        size,
                        desc: high(desc),
                        avail: u64::from(avail),
                        used: u64::from(used),
                    };
                }
            }
            4 => {
                if !active && let Some(queues) = queues(&gpu, &configs, negotiated, &memory) {
                    active = gpu
                        .activate(memory.clone(), interrupt.clone(), queues)
                        .is_ok();
                }
            }
            5 => {
                let Some(index) = input.u8() else { break };
                if active {
                    gpu.queue_notify(u16::from(index & 1));
                }
            }
            6 => {
                gpu.reset();
                assert!(gpu.reset_settled(), "a 2D device settles at its reset");
                active = false;
                negotiated = 0;
                configs = [QueueConfig::default(); 2];
            }
            7 => {
                let (Some(offset), Some(len)) = (input.u32(), input.u16()) else {
                    break;
                };
                fill(&memory, offset, input.up_to(usize::from(len % 4096)));
            }
            8 => {
                let saved = gpu.save_state().expect("save the 2D device");
                let mut fresh = Gpu::new("virtio-gpu-fuzz");
                fresh
                    .restore_state(&saved)
                    .expect("restore what the device saved into a fresh device");
                gpu.restore_state(&saved)
                    .expect("restore what the device saved");
                if !sink {
                    assert_eq!(
                        gpu.save_state().expect("save again"),
                        fresh.save_state().expect("save the fresh device"),
                        "a restored device saves the same state"
                    );
                }
            }
            9 => {
                // What the display and the console read.
                let _ = gpu.frame();
                let _ = gpu.cursor();
                let _ = gpu.mode();
                let _ = gpu.scanout_active();
            }
            10 => {
                let (Some(width), Some(height)) = (input.u16(), input.u16()) else {
                    break;
                };
                let _ = gpu.request_size(u32::from(width), u32::from(height));
            }
            _ => {
                // A command on the preamble's control queue, then a kick.
                let (Some(head), Some(len), Some(response)) =
                    (input.u8(), input.u16(), input.u16())
                else {
                    break;
                };
                let request = input.up_to(usize::from(len % 0x800));
                put(
                    &memory,
                    u16::from(head),
                    request,
                    u32::from(response % 0x801),
                );
                if active {
                    gpu.queue_notify(0);
                }
            }
        }
    }
    gpu.reset();
    Some(memory)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apple::agx::fuzzing::Mutator;
    use crate::storage_fuzzing::tests::input;

    fn command(data: &mut Vec<u8>, head: u8, kind: u32, words: &[u32]) {
        let mut request = vec![0u8; 24];
        request[..4].copy_from_slice(&kind.to_le_bytes());
        for word in words {
            request.extend_from_slice(&word.to_le_bytes());
        }
        data.push(11);
        data.push(head);
        data.extend_from_slice(&(request.len() as u16).to_le_bytes());
        data.extend_from_slice(&0x800u16.to_le_bytes());
        data.extend_from_slice(&request);
    }

    /// What a 2D driver does on the preamble's queues: display info, a
    /// 64x64 resource with two backing pages that cross from the first
    /// region into the second, a scanout, a transfer, a flush, the cursor
    /// from the same resource, a read of the frame, and a snapshot.
    fn seed() -> Vec<u8> {
        let mut data = vec![0];
        let mut pixels = Vec::new();
        for i in 0..64 * 64u32 {
            pixels.extend_from_slice(&(i | 0xff00_0000).to_le_bytes());
        }
        // The backing: 0x3_e000 for 8 KiB, then 0x4_0000 for 8 KiB.
        for (at, chunk) in pixels.chunks(4000).enumerate() {
            data.push(7);
            data.extend_from_slice(&(0x3_e000 + at as u32 * 4000).to_le_bytes());
            data.extend_from_slice(&(chunk.len() as u16).to_le_bytes());
            data.extend_from_slice(chunk);
        }
        command(&mut data, 0, 0x100, &[]);
        command(&mut data, 1, 0x101, &[1, 1, 64, 64]);
        command(
            &mut data,
            2,
            0x106,
            &[1, 2, 0x3_e000, 0, 0x2000, 0, 0x4_0000, 0, 0x2000, 0],
        );
        command(&mut data, 3, 0x103, &[0, 0, 64, 64, 0, 1]);
        command(&mut data, 4, 0x105, &[0, 0, 64, 64, 0, 0, 1, 0]);
        command(&mut data, 5, 0x104, &[0, 0, 64, 64, 1, 0]);
        command(&mut data, 6, 0x10a, &[0, 0]);
        // The cursor queue: UPDATE_CURSOR from resource 1, at 0x7000.
        let mut cursor = vec![0u8; 24];
        cursor[..4].copy_from_slice(&0x300u32.to_le_bytes());
        for word in [0u32, 10, 20, 0, 1, 2, 3, 0] {
            cursor.extend_from_slice(&word.to_le_bytes());
        }
        data.push(7);
        data.extend_from_slice(&0x7000u32.to_le_bytes());
        data.extend_from_slice(&(cursor.len() as u16).to_le_bytes());
        data.extend_from_slice(&cursor);
        let mut desc = [0u8; 16];
        desc[..8].copy_from_slice(&0x7000u64.to_le_bytes());
        desc[8..12].copy_from_slice(&(cursor.len() as u32).to_le_bytes());
        data.push(7);
        data.extend_from_slice(&0x4000u32.to_le_bytes());
        data.extend_from_slice(&16u16.to_le_bytes());
        data.extend_from_slice(&desc);
        data.push(7);
        data.extend_from_slice(&0x5000u32.to_le_bytes());
        data.extend_from_slice(&6u16.to_le_bytes());
        data.extend_from_slice(&[0, 0, 1, 0, 0, 0]);
        data.extend_from_slice(&[5, 1, 9, 8]);
        // Unref the resource on the scanout, then a reset.
        command(&mut data, 7, 0x102, &[1, 0]);
        data.extend_from_slice(&[9, 6]);
        data
    }

    #[test]
    fn the_seed_draws_and_sets_a_cursor() {
        let memory = run(&seed()).unwrap();
        // Eight commands answered on the control queue, each with the
        // answer it asks for: display info, OK for the 2D commands, EDID.
        let used: u16 = memory.read_obj(GuestAddress(0x3002)).unwrap();
        assert_eq!(used, 8);
        let answers = [
            0x1101u32, 0x1100, 0x1100, 0x1100, 0x1100, 0x1100, 0x1104, 0x1100,
        ];
        for (head, answer) in answers.into_iter().enumerate() {
            let at = REQUESTS + head as u64 * 0x1000 + 0x800;
            let kind: u32 = memory.read_obj(GuestAddress(at)).unwrap();
            assert_eq!(kind, answer, "the answer of command {head}");
        }
        let mut sink = seed();
        sink[0] = 2;
        one(&sink);
    }

    /// The merge bar's fuzzing of the device: a fixed count of mutated
    /// scripts, with no wall-clock limit.
    #[test]
    fn the_device_takes_mutated_scripts_without_a_panic() {
        let mut mutator = Mutator::new(0x2641);
        let seed = seed();
        for round in 0..300 {
            let mut data = if round % 2 == 0 {
                seed.clone()
            } else {
                input(&mut mutator, 1)
            };
            let len = 16 + (mutator.step() % 256) as usize;
            let tail = input(&mut mutator, len);
            if round % 3 == 0 {
                data = seed.clone();
                let at = 1 + (mutator.step() as usize % (data.len() - 1));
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
