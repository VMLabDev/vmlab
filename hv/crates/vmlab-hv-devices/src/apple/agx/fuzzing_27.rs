//! The driver's side of the first jobs of 27.3.1 (card #3444), over the
//! [`Scene`] of `fuzzing.rs`: its init data, a render, a compute job and a
//! signal, for the tests (`tests/jobs_27.rs`) and the fuzz target
//! `apple_agx` (card #3526). The data is made up. The places of the fields are
//! what Apple's driver writes in our own boots (TR), as offsets that this file
//! has beside those of the table.

use super::fuzzing::{self, Scene};
use super::initdata::{self, Version};
use super::queue::{self, pipe};

pub const VERTEX_PARAMS: u64 = fuzzing::RUN_VERTEX + 0x38;
pub const FRAGMENT_PARAMS: u64 = fuzzing::RUN_FRAGMENT + 0x80;
pub const USC_BASE: u64 = 0x11_0000_0000;
/// The `GpuContextData` of both queues: made up, and at no page of the scene.
pub const GPU_CONTEXT: u64 = fuzzing::KVA + 0x1000_0000;

/// The scene of 27.3.1 with the render in its queues, not kicked.
pub fn scene() -> Scene {
    let scene = Scene::empty();
    scene.map_kernel();
    write_init_data(&scene, [1, 2, 3, 4]);
    scene.map_user();
    write_render(&scene);
    for info in [fuzzing::VTX_INFO, fuzzing::FRAG_INFO] {
        scene.kwrite64(info + 0x7c, GPU_CONTEXT);
    }
    scene
}

/// What Apple's driver of 27.3.1 leaves (card #3261, G1560), with addresses
/// of ours: the firmware status in another field, and each channel to the firmware as three
/// state words, 0x10 apart, and the messages. The model knows no version words
/// of 27.3.1, so `ver` is made up.
pub fn write_init_data(scene: &Scene, ver: [u16; 4]) {
    let table = Version::V27_3.table();
    scene.write_init_data(ver);
    scene.kwrite(fuzzing::INIT + initdata::init::FW_STATUS, &[0; 8]);
    scene.kwrite64(fuzzing::INIT + table.fw_status, fuzzing::FW_STATUS);
    let mut rp = vec![0u8; 0x300];
    let mut put = |at: u64, value: u64| {
        rp[at as usize..at as usize + 8].copy_from_slice(&value.to_le_bytes())
    };
    for n in 0..=fuzzing::DEVICE_CONTROL {
        let at = table.pipes + n as u64 * table.tx_size;
        for word in 0..3 {
            put(at + word * 8, fuzzing::ring_state(n) + word * 0x10);
        }
        put(at + table.tx_ring, fuzzing::ring_messages(n));
    }
    let to_driver = [table.event, table.fw_log, table.ktrace, table.stats];
    for (n, at) in to_driver.into_iter().enumerate() {
        put(at, fuzzing::ring_state(fuzzing::EVENT + n));
        put(at + 8, fuzzing::ring_messages(fuzzing::EVENT + n));
    }
    scene.kwrite(fuzzing::RUNTIME, &rp);
}

/// The stamp and the firmware's stamp of an event slot.
pub fn stamps(slot: u32) -> (u64, u64) {
    let at = 4 * u64::from(slot);
    (fuzzing::STAMPS + at, fuzzing::FW_STAMPS + at)
}

/// The start, the timestamps around the wait, the finalize operation and the
/// end of a microsequence, each with the size that it has.
pub fn microsequence(start: Vec<u8>, finalize: Vec<u8>, pipe_type: u32, stamp: u64) -> Vec<u8> {
    let mut ops = start;
    for (header, target) in [(0x8000_0003u32, 0), (3, 8)] {
        if target != 0 {
            ops.extend_from_slice(&(1u32 << (8 * (pipe_type + 1))).to_le_bytes());
        }
        let mut at = vec![0u8; 0x4c];
        at[..4].copy_from_slice(&header.to_le_bytes());
        at[0x14..0x1c].copy_from_slice(&(stamp + target).to_le_bytes());
        ops.extend(at);
    }
    ops.extend(finalize);
    ops.extend_from_slice(&0x4000_0002u32.to_le_bytes());
    // The driver gives a size past the end.
    ops.extend_from_slice(&[0; 0x20]);
    ops
}

/// `size` bytes with 64-bit values at their places.
pub fn words(size: usize, fields: &[(usize, u64)]) -> Vec<u8> {
    let mut bytes = vec![0u8; size];
    for (at, value) in fields {
        let value = value.to_le_bytes();
        let len = 8.min(size - at);
        bytes[*at..at + len].copy_from_slice(&value[..len]);
    }
    bytes
}

fn message(pipe_type: u32, info: u64, slot: u32) -> Vec<u8> {
    let tail = u64::from(pipe_type) | 2 << 32 | u64::from(slot) << 48 | 1 << 56;
    words(0x18, &[(0x08, info), (0x10, tail)])
}

/// The pipe message of a queue, on the channel of its pipe.
pub fn kick(scene: &Scene, pipe_type: u32, info: u64, slot: u32) {
    let ring = fuzzing::pipe_ring(pipe_type, 0);
    let message = message(pipe_type, info, slot);
    scene.put(ring, &message, initdata::PIPE_COUNT, 0x20);
}

/// The render of 27.3.1 in the queues, not kicked.
pub fn write_render(scene: &Scene) {
    let (vtx, frag) = (fuzzing::VTX_SLOT, fuzzing::FRAG_SLOT);
    for slot in 0..queue::STAMP_SLOTS {
        scene.kwrite32(stamps(slot).0, slot << 24);
        scene.kwrite32(stamps(slot).1, 0);
    }
    for (info, state, ring, commands) in [
        (
            fuzzing::VTX_INFO,
            fuzzing::VTX_RING_STATE,
            fuzzing::VTX_RING,
            [fuzzing::INIT_BUFFER, fuzzing::RUN_VERTEX],
        ),
        (
            fuzzing::FRAG_INFO,
            fuzzing::FRAG_RING_STATE,
            fuzzing::FRAG_RING,
            [fuzzing::BARRIER, fuzzing::RUN_FRAGMENT],
        ),
    ] {
        scene.kwrite(state, &words(0x70, &[(0x40, 2), (0x50, 0x500)]));
        scene.kwrite(info, &words(0x90, &[(0, state), (8, ring)]));
        for (n, command) in commands.into_iter().enumerate() {
            scene.kwrite64(ring + 8 * n as u64, command);
        }
    }
    scene.kwrite(fuzzing::INIT_BUFFER, &words(0x20, &[(0, 6)]));
    let fw_stamp = stamps(vtx).1;
    let value = u64::from(fuzzing::VTX_VALUE);
    let barrier = [(0, 4), (4, fw_stamp), (0xc, fw_stamp), (0x14, value)];
    scene.kwrite(fuzzing::BARRIER, &words(0x40, &barrier));

    let context = u64::from(fuzzing::VM_SLOT);
    let command =
        |at: u64, size, pipe_type: u64, head: [(usize, u64); 2], meta: usize, slot, value| {
            let mut fields = vec![(0, pipe_type), (0x0c, context)];
            fields.extend(head);
            let (stamp, fw_stamp) = stamps(slot);
            fields.extend([
                (meta + 0x04, stamp),
                (meta + 0x0c, fw_stamp),
                (meta + 0x14, u64::from(value) | u64::from(slot) << 32),
            ]);
            scene.kwrite(at, &words(size, &fields));
        };

    // Each finalize operation has the firmware's stamp and its value.
    let start = [(0, 5), (0x0c, VERTEX_PARAMS), (0x3c, context)];
    let end = [(0, 6), (0x48, fw_stamp), (0x50, value)];
    let (start, end) = (words(0x19c, &start), words(0x9c, &end));
    let ops = microsequence(start, end, pipe::VERTEX, fuzzing::TIMESTAMPS + 0x20);
    scene.kwrite(fuzzing::VTX_MICROSEQ, &ops);
    let head = [(0x46c, fuzzing::VTX_MICROSEQ), (0x474, ops.len() as u64)];
    let (at, value) = (fuzzing::RUN_VERTEX, fuzzing::VTX_VALUE);
    command(at, 0x640, 0, head, 0x580, vtx, value);
    // The stream and the tiling parameter, where 13.5 has them.
    scene.kwrite64(VERTEX_PARAMS + 0x90, fuzzing::VDM_STREAM);
    scene.kwrite32(VERTEX_PARAMS + 0x3ac, 0x8000);

    let params2 = fuzzing::RUN_FRAGMENT + 0x3c8;
    let start = [
        (0, 7),
        (4, params2),
        (0x0c, FRAGMENT_PARAMS),
        (0x54, context),
    ];
    let value = u64::from(fuzzing::FRAG_VALUE);
    let end = [(0, 8), (0x0c, stamps(frag).1), (0x14, value)];
    let (start, end) = (words(0x1b4, &start), words(0xbc, &end));
    let ops = microsequence(start, end, pipe::FRAGMENT, fuzzing::TIMESTAMPS + 0x30);
    scene.kwrite(fuzzing::FRAG_MICROSEQ, &ops);
    let head = [(0x14, fuzzing::FRAG_MICROSEQ), (0x1c, ops.len() as u64)];
    let (at, value) = (fuzzing::RUN_FRAGMENT, fuzzing::FRAG_VALUE);
    command(at, 0x980, 1, head, 0x8e4, frag, value);
    scene.kwrite32(FRAGMENT_PARAMS + 0x38, 64);
    scene.kwrite32(FRAGMENT_PARAMS + 0x3c, 32);
    scene.kwrite64(FRAGMENT_PARAMS + 0x140, USC_BASE);
    // What the operations write through.
    for (n, at) in [(0u64, 0x20u64), (1, 0x28), (2, 0x30), (3, 0x38)] {
        scene.kwrite64(fuzzing::TIMESTAMPS + at, fuzzing::USER_TIMESTAMPS + 8 * n);
    }
}

/// A compute job with `count` attachments in place of the vertex job, alone in
/// its queue and with its stamps.
pub fn compute_for_vertex(scene: &Scene, count: u32) {
    let at = fuzzing::RUN_VERTEX;
    let (slot, value) = (fuzzing::VTX_SLOT, u64::from(fuzzing::VTX_VALUE));
    let (stamp, fw_stamp) = stamps(slot);
    let context = u64::from(fuzzing::VM_SLOT);
    let start = [
        (0, 0x0b),
        (0x0c, at + 0x68),
        (0x24, context),
        (0x50, 0x15_0010_0000),
        (0x58, 0x300),
        (0x150, u64::from(count)),
    ];
    let end = [(0, 0x0c), (0x2c, fw_stamp), (0x34, value)];
    let (start, end) = (words(0x16c, &start), words(0x84, &end));
    let ops = microsequence(start, end, pipe::COMPUTE, fuzzing::TIMESTAMPS + 0x20);
    scene.kwrite(fuzzing::VTX_MICROSEQ, &ops);
    let command = [
        (0, 3),
        (0x0c, context),
        (0x68 + 0x08, fuzzing::VDM_STREAM),
        (0x68 + 0x30, USC_BASE),
        (0x1e8, fuzzing::VTX_MICROSEQ),
        (0x1f0, ops.len() as u64),
        // The sampler heap (card #3483), its count and one less.
        (0x284, 0x15_0020_0000),
        (0x28c, 9 | 8 << 32),
        (0x298, stamp),
        (0x2a0, fw_stamp),
        (0x2a8, value | u64::from(slot) << 32),
    ];
    scene.kwrite(at, &words(0x340, &command));
    scene.kwrite64(fuzzing::VTX_RING, at);
    scene.kwrite32(fuzzing::VTX_RING_STATE + 0x40, 1);
}

/// G1972: a command that gives the hardware nothing in place of the fragment
/// job, behind its barrier, or with `start` one that has a start operation.
pub fn signal_for_fragment(scene: &Scene, start: bool) {
    let (stamp, fw_stamp) = stamps(fuzzing::FRAG_SLOT);
    let value = u64::from(fuzzing::FRAG_VALUE);
    let mut ops = words(0x4c, &[(0, 0x0e), (0x30, fw_stamp), (0x38, value)]);
    if start {
        ops = words(0x1b4, &[(0, 7), (0x0c, FRAGMENT_PARAMS), (0x54, 1)]);
    }
    ops.extend_from_slice(&0x4000_0002u32.to_le_bytes());
    scene.kwrite(fuzzing::FRAG_MICROSEQ, &ops);
    let signal = [
        (0, 9),
        (0x14, u64::from(fuzzing::VM_SLOT)),
        (0x1c, fuzzing::FRAG_MICROSEQ),
        (0x24, ops.len() as u64),
        (0x30, stamp),
        (0x38, fw_stamp),
        (0x40, value | u64::from(fuzzing::FRAG_SLOT) << 32),
    ];
    scene.kwrite(fuzzing::RUN_FRAGMENT, &words(0x100, &signal));
}
