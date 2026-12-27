//! G1867 (card #3444): the first jobs of 27.3.1. The data is made up. The
//! places of the fields are what Apple's driver writes in our own boots (TR),
//! as offsets that this file has beside those of the table.

use super::*;

const VERTEX_PARAMS: u64 = fuzzing::RUN_VERTEX + 0x38;
const FRAGMENT_PARAMS: u64 = fuzzing::RUN_FRAGMENT + 0x80;
const USC_BASE: u64 = 0x11_0000_0000;
/// The doorbell of the pipes: a message of its own type.
const PIPE_DOORBELL: u64 = 0x83 << MSG_SHIFT;

fn stamps(slot: u32) -> (u64, u64) {
    let at = 4 * u64::from(slot);
    (fuzzing::STAMPS + at, fuzzing::FW_STAMPS + at)
}

/// The start, the timestamps around the wait, the finalize operation and the
/// end of a microsequence, each with the size that it has.
fn microsequence(start: Vec<u8>, finalize: Vec<u8>, pipe_type: u32, stamp: u64) -> Vec<u8> {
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

fn words(size: usize, fields: &[(usize, u64)]) -> Vec<u8> {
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

fn kick(scene: &Scene, pipe_type: u32, info: u64, slot: u32) {
    let ring = fuzzing::pipe_ring(pipe_type, 0);
    let message = message(pipe_type, info, slot);
    scene.put(ring, &message, initdata::PIPE_COUNT, 0x20);
}

/// The render of 27.3.1 in the queues, not kicked.
fn write_render(scene: &Scene) {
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

/// The GPU of 27.3.1 after `Initialize`, with the render in its queues.
fn gpu_with_render() -> (Asc, Scene, Seen) {
    let seen = Seen::default();
    let scene = Scene::empty();
    let ticks = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let clock: Clock = Arc::new(move || ticks.fetch_add(1000, Ordering::SeqCst) + 1000);
    let firmware = Firmware::new("apple/agx-test", scene.memory.clone(), REGIONS)
        .with_release("27.3.1")
        .with_renderer(Box::new(seen.clone()))
        .with_clock(clock);
    let mut asc = gpu_of(&scene.memory, firmware);
    start_cpu(&mut asc);
    map_kernel(&scene.memory);
    write_init_data_27(&scene.memory);
    boot_rtkit(&mut asc);
    for ep in [EP_FIRMWARE, EP_DOORBELL] {
        let start = (u64::from(ep) << 32) | STARTEP_FLAG;
        send(&mut asc, EP_MGMT, with_kind(MGMT_STARTEP, start));
    }
    let initialize = initdata::Version::V27_3.table().initialize;
    put_device_control_27(&scene.memory, [initialize, 0, 0]);
    let init = (MSG_INIT << MSG_SHIFT) | (INIT & ((1 << INIT_DATA_BITS) - 1));
    send(&mut asc, EP_FIRMWARE, init);
    scene.map_user();
    write_render(&scene);
    (asc, scene, seen)
}

fn kick_both(asc: &mut Asc, scene: &Scene) {
    // The driver rings for the vertex queue alone.
    kick(
        scene,
        pipe::FRAGMENT,
        fuzzing::FRAG_INFO,
        fuzzing::FRAG_SLOT,
    );
    kick(scene, pipe::VERTEX, fuzzing::VTX_INFO, fuzzing::VTX_SLOT);
    send(asc, EP_DOORBELL, PIPE_DOORBELL);
}

fn logged(asc: &mut Asc, words: &str) -> usize {
    let lines = &asc.agx_function().unwrap().logged;
    lines.iter().filter(|line| line.contains(words)).count()
}

/// Both jobs reach the renderer with what 13.5 would give it, and then the
/// driver gets its stamps, timestamps, pointers and one `Flag`.
#[test]
fn a_render_of_27_3_1_runs_and_completes_both_stamps() {
    let (mut asc, scene, seen) = gpu_with_render();
    kick_both(&mut asc, &scene);
    assert_eq!(poll(&mut asc), vec![RX_DOORBELL]);
    let jobs = seen.0.lock().unwrap().clone();
    let seen: Vec<_> = jobs.iter().map(|j| (j.pipe, j.vm_slot, j.stream)).collect();
    let (context, stream) = (fuzzing::VM_SLOT, fuzzing::VDM_STREAM);
    let want = [pipe::VERTEX, pipe::FRAGMENT].map(|p| (p, context, stream));
    assert_eq!(seen, want);
    let render = jobs[1].fragment.unwrap();
    assert_eq!((render.width, render.height), (64, 32));
    assert_eq!(render.usc_base, USC_BASE);
    for (slot, value) in [
        (fuzzing::VTX_SLOT, fuzzing::VTX_VALUE),
        (fuzzing::FRAG_SLOT, fuzzing::FRAG_VALUE),
    ] {
        let (stamp, fw_stamp) = stamps(slot);
        assert_eq!(scene.kread32(stamp), value);
        assert_eq!(scene.kread32(fw_stamp), value);
    }
    for state in [fuzzing::VTX_RING_STATE, fuzzing::FRAG_RING_STATE] {
        assert_eq!((scene.kread32(state), scene.kread32(state + 0x30)), (2, 2));
    }
    let times: Vec<_> = (0..4)
        .map(|n| scene.kread64(fuzzing::USER_TIMESTAMPS + 8 * n))
        .collect();
    assert!(times[0] > 0 && times.is_sorted(), "{times:?}");
    let slots = 1 << fuzzing::VTX_SLOT | 1 << fuzzing::FRAG_SLOT;
    assert_eq!(event(&scene, 0), (1, [slots, 0, 0, 0]));
    assert_eq!(scene.kread32(fuzzing::ring_state(fuzzing::EVENT) + 0x20), 1);
}

/// The guest is hostile input: a slot, a microsequence, an operation or a
/// queue that does not fit is refused by name, and no event of 13.5 goes to a
/// driver whose error events the model does not know.
#[test]
fn a_job_of_27_3_1_that_does_not_fit_is_refused_by_name() {
    type Break = fn(&Scene);
    let cases: [(&str, Break); 6] = [
        ("names stamp slot 128", |s| {
            s.kwrite32(fuzzing::RUN_VERTEX + 0x580 + 0x18, 128)
        }),
        ("with a microsequence of 16385 bytes", |s| {
            s.kwrite32(fuzzing::RUN_VERTEX + 0x474, 0x4001)
        }),
        // The start operation of a vertex job at 13.5.
        ("operation 0x22 at", |s| {
            s.kwrite32(fuzzing::VTX_MICROSEQ, 0x22)
        }),
        ("an empty operation at", |s| {
            s.kwrite32(fuzzing::VTX_MICROSEQ, 0)
        }),
        ("a start operation of pipe 1", |s| {
            let size = s.kread32(fuzzing::RUN_FRAGMENT + 0x1c);
            s.kwrite64(fuzzing::RUN_VERTEX + 0x46c, fuzzing::FRAG_MICROSEQ);
            s.kwrite32(fuzzing::RUN_VERTEX + 0x474, size);
        }),
        ("with a ring of 65537", |s| {
            s.kwrite32(fuzzing::VTX_RING_STATE + 0x50, 0x1_0001)
        }),
    ];
    for (why, damage) in cases {
        let (mut asc, scene, seen) = gpu_with_render();
        damage(&scene);
        kick_both(&mut asc, &scene);
        assert_eq!(poll(&mut asc), vec![], "{why}");
        assert_eq!(logged(&mut asc, why), 1, "{why}");
        assert!(seen.0.lock().unwrap().is_empty(), "{why}");
        let events = fuzzing::ring_state(fuzzing::EVENT) + 0x20;
        assert_eq!(scene.kread32(events), 0, "{why}");
    }
}

/// G1972: a command that gives the hardware nothing waits behind its barrier,
/// writes its stamps and fires its slot. A start operation in it is refused.
#[test]
fn a_signal_waits_writes_its_stamps_and_starts_nothing() {
    for start in [false, true] {
        let (mut asc, scene, seen) = gpu_with_render();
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

        kick(
            &scene,
            pipe::FRAGMENT,
            fuzzing::FRAG_INFO,
            fuzzing::FRAG_SLOT,
        );
        send(&mut asc, EP_DOORBELL, PIPE_DOORBELL | 1);
        assert_eq!(poll(&mut asc), vec![]);
        assert_eq!(scene.kread32(fw_stamp), 0, "it waits for the vertex job");
        kick(&scene, pipe::VERTEX, fuzzing::VTX_INFO, fuzzing::VTX_SLOT);
        send(&mut asc, EP_DOORBELL, PIPE_DOORBELL);
        assert_eq!(poll(&mut asc), vec![RX_DOORBELL]);
        let jobs: Vec<_> = seen.0.lock().unwrap().iter().map(|j| j.pipe).collect();
        assert_eq!(jobs, [pipe::VERTEX]);
        let refused = logged(&mut asc, "in a job of no pipe");
        let ended = scene.kread32(stamp) == value as u32 && scene.kread32(fw_stamp) == value as u32;
        assert_eq!((refused, ended), (usize::from(start), !start));
        let fired = 1 << fuzzing::VTX_SLOT | u32::from(!start) << fuzzing::FRAG_SLOT;
        assert_eq!(event(&scene, 0), (1, [fired, 0, 0, 0]));
        // Only the renders count as jobs of a pipe.
        assert_eq!(asc.agx_function().unwrap().state().queues.jobs, [1, 0, 0]);
    }
}

/// G1971: the number of the firmware in the handoff is that of its release.
#[test]
fn the_magic_number_of_the_handoff_is_that_of_the_release() {
    for (release, magic) in [("13.5", MAGIC), ("27.3.1", 0x4b1d_0000_0000_0003)] {
        let memory = memory();
        let firmware = Firmware::new("apple/agx-test", memory.clone(), REGIONS);
        let mut asc = gpu_of(&memory, firmware.with_release(release));
        start_cpu(&mut asc);
        let handoff = Handoff::new(&memory, REGIONS.handoff);
        assert_eq!(handoff.read_u64(handoff::MAGIC_FW), magic, "{release}");
    }
}

/// G1974: a compute job with one attachment reaches the renderer, and more
/// attachments than the list has room for are refused.
#[test]
fn a_compute_job_of_27_3_1_runs_and_completes_its_stamps() {
    for count in [1u32, 17] {
        let (mut asc, scene, seen) = gpu_with_render();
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
        kick(&scene, pipe::COMPUTE, fuzzing::VTX_INFO, slot);
        send(&mut asc, EP_DOORBELL, PIPE_DOORBELL | 2);
        poll(&mut asc);
        let jobs = seen.0.lock().unwrap().clone();
        if count == 17 {
            assert_eq!(logged(&mut asc, "with 17 attachments"), 1);
            assert!(jobs.is_empty());
            continue;
        }
        let job = &jobs[0];
        assert_eq!((jobs.len(), job.pipe), (1, pipe::COMPUTE));
        assert_eq!((job.stream, job.usc_base), (fuzzing::VDM_STREAM, USC_BASE));
        assert_eq!(job.vm_slot, fuzzing::VM_SLOT);
        assert_eq!((job.sampler_heap, job.sampler_count), (0x15_0020_0000, 9));
        assert_eq!(job.attachments, [(0x15_0010_0000, 0x300)]);
        assert_eq!(scene.kread32(stamp), fuzzing::VTX_VALUE);
        assert_eq!(scene.kread32(fw_stamp), fuzzing::VTX_VALUE);
        assert_eq!(event(&scene, 0), (1, [1 << slot, 0, 0, 0]));
    }
}

/// Card #3526: the message 0x13 ends a GPU context. The model drops the vertex
/// stream and the passed barrier of the context that it names, though both
/// context bytes are 0xff, and its queues. One that names another context or
/// none drops nothing. The message 0x22 stays without effect, with one line.
#[test]
fn a_destroyed_context_of_27_3_1_takes_what_it_left_with_it() {
    const OLD: u64 = KVA + 0xe_0000;
    const NEW: u64 = KVA + 0xe_4000;
    let (mut asc, scene, _) = gpu_with_render();
    let owner = |context: u64| {
        for info in [fuzzing::VTX_INFO, fuzzing::FRAG_INFO] {
            scene.kwrite64(info + 0x7c, context);
        }
    };
    let left = |asc: &mut Asc| {
        let queues = &asc.agx_function().unwrap().state().queues;
        (
            queues.queues.len(),
            queues.streams.len(),
            queues.passed.len(),
        )
    };
    let control = |asc: &mut Asc, kind: u32, context: u64| {
        let ring = fuzzing::ring_messages(fuzzing::DEVICE_CONTROL);
        let state = fuzzing::ring_state(fuzzing::DEVICE_CONTROL);
        let at = u64::from(scene.kread32(state + 0x20));
        scene.kwrite64(ring + at * 0x40 + 0x0c, context);
        put_device_control_27(&scene.memory, [kind, 0, 0x00ff_ff02]);
        send(asc, EP_DOORBELL, 0x84 << MSG_SHIFT | DOORBELL_DEVCTRL);
        assert_eq!(u64::from(scene.kread32(state)), at + 1);
    };
    let fragment = |asc: &mut Asc| {
        let (info, slot) = (fuzzing::FRAG_INFO, fuzzing::FRAG_SLOT);
        kick(&scene, pipe::FRAGMENT, info, slot);
        send(asc, EP_DOORBELL, PIPE_DOORBELL | 1);
    };

    // A queue that waits at its barrier.
    owner(OLD);
    fragment(&mut asc);
    assert_eq!(left(&mut asc), (1, 0, 0));
    control(&mut asc, 0x13, NEW);
    assert_eq!(left(&mut asc), (1, 0, 0));
    control(&mut asc, 0x13, OLD);
    assert_eq!(left(&mut asc), (0, 0, 0));

    // A vertex job without its fragment job, and a barrier that was passed.
    kick(&scene, pipe::VERTEX, fuzzing::VTX_INFO, fuzzing::VTX_SLOT);
    send(&mut asc, EP_DOORBELL, PIPE_DOORBELL);
    scene.kwrite32(fuzzing::FRAG_RING_STATE + 0x40, 1);
    fragment(&mut asc);
    assert_eq!(left(&mut asc), (0, 1, 1));
    // The queues are a new context's by now.
    owner(NEW);
    for (kind, context) in [(0x13, NEW), (0x13, 0), (0x22, OLD), (0x22, OLD)] {
        control(&mut asc, kind, context);
        assert_eq!(left(&mut asc), (0, 1, 1), "{kind:#x} {context:#x}");
    }
    control(&mut asc, 0x13, OLD);
    assert_eq!(left(&mut asc), (0, 0, 0));
    assert_eq!(logged(&mut asc, "device control 0x22"), 1);
    assert_eq!(logged(&mut asc, "device control 0x13"), 0);
}
