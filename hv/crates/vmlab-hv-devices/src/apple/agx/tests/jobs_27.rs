//! G1867 (card #3444): the first jobs of 27.3.1, which `fuzzing_27.rs` lays
//! out.

use super::*;
use crate::apple::agx::fuzzing_27::{
    USC_BASE, compute_for_vertex, kick, signal_for_fragment, stamps, write_render,
};

/// The doorbell of the pipes: a message of its own type.
const PIPE_DOORBELL: u64 = 0x83 << MSG_SHIFT;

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
        signal_for_fragment(&scene, start);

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
        let slot = fuzzing::VTX_SLOT;
        let (stamp, fw_stamp) = stamps(slot);
        compute_for_vertex(&scene, count);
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

/// G2272 (card #3578): the driver of 27.3.1 finds its request to sleep
/// answered when the firmware sleeps, and not before. The word is in a
/// structure that the init data names, here at a page of ours.
#[test]
fn the_firmware_of_27_3_1_answers_the_request_to_sleep_when_it_sleeps() {
    let (mut asc, scene, _) = gpu_with_render();
    let request = &initdata::Version::V27_3.table().sleep_request;
    let structure = fuzzing::FW_STATUS + 0x100;
    let sleeps = |asc: &mut Asc| {
        for kind in [MGMT_SET_AP_PWR_STATE, MGMT_SET_IOP_PWR_STATE] {
            assert_eq!(scene.kread32(structure + request.word), 1);
            send(asc, EP_MGMT, with_kind(kind, u64::from(PWR_IDLE)));
        }
        let ack = |kind| (EP_MGMT, with_kind(kind, u64::from(PWR_IDLE)));
        let want = [MGMT_SET_AP_PWR_STATE, MGMT_SET_IOP_PWR_STATE_ACK].map(ack);
        assert_eq!(poll(asc), want);
    };
    scene.kwrite64(fuzzing::INIT + request.structure, structure);
    for (n, word) in [0x11, 1, 0x22].into_iter().enumerate() {
        scene.kwrite32(structure + request.word - 4 + 4 * n as u64, word);
    }
    sleeps(&mut asc);
    let words = [0, 4, 8].map(|n| scene.kread32(structure + request.word - 4 + n));
    assert_eq!(words, [0x11, 0, 0x22]);
}

/// The init data is the guest's: a structure that does not map is no request.
#[test]
fn a_request_to_sleep_that_does_not_map_stops_no_sleep() {
    let (mut asc, scene, _) = gpu_with_render();
    let request = &initdata::Version::V27_3.table().sleep_request;
    for structure in [0, 0x10, u64::MAX - 3] {
        scene.kwrite64(fuzzing::INIT + request.structure, structure);
        assert!(!asc.agx_function().unwrap().sleeps());
    }
}
