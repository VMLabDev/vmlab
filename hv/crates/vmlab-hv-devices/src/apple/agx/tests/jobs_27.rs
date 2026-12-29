//! G1867 (card #3444): the first jobs of 27.3.1, which `fuzzing_27.rs` lays
//! out.

use std::sync::atomic::AtomicU64;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use super::*;
use crate::apple::agx::fuzzing_27::{
    USC_BASE, compute_for_vertex, kick, signal_for_fragment, stamps, write_render,
};
use crate::apple::agx::queue::Stop;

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

/// The first five words of an event: the type and what it says.
fn event_words(scene: &Scene, n: u64) -> [u32; 5] {
    let at = fuzzing::ring_messages(fuzzing::EVENT) + n * 0x48;
    [0, 1, 2, 3, 4].map(|word| scene.kread32(at + 4 * word))
}

/// The driver takes the failed job of a queue off it, with the value of its
/// stamp.
fn recover(asc: &mut Asc, scene: &Scene, pipe_type: u32, info: u64, value: u32) {
    let ring = fuzzing::ring_messages(fuzzing::DEVICE_CONTROL);
    let at = scene.kread32(fuzzing::ring_state(fuzzing::DEVICE_CONTROL) + 0x20);
    let at = ring + u64::from(at) * 0x40;
    put_device_control_27(&scene.memory, [0x09, pipe_type, info as u32]);
    scene.kwrite64(at + 0x08, info);
    scene.kwrite32(at + 0x10, value);
    send(asc, EP_DOORBELL, 0x84 << MSG_SHIFT | DOORBELL_DEVCTRL);
}

/// The stage word of a stop.
const STAGE: u64 = fuzzing::FW_STATUS + 0x4c00;

/// The count of the halts, the word of a halt on request and the stage of the
/// stop.
fn halts(scene: &Scene) -> (u64, u32, u32) {
    (
        scene.kread64(fuzzing::FW_STATUS + 0x4bf0),
        scene.kread32(fuzzing::FW_STATUS + 0x4c10),
        scene.kread32(STAGE),
    )
}

/// The driver lets the stopped firmware go on, finds it stopped a second time,
/// and ends the stop.
fn restart(asc: &mut Asc, scene: &Scene) {
    assert_eq!(scene.kread32(STAGE), 1);
    scene.kwrite32(STAGE, 2);
    look(asc);
    assert_eq!(scene.kread32(STAGE), 3);
    look(asc);
    assert_eq!(scene.kread32(STAGE), 3, "it waits for the driver");
    scene.kwrite32(STAGE, 0);
    look(asc);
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

/// G2566 and G2567 (card #3640), mark TR: a vertex and a fragment job name the
/// sampler heap of their encoder, 0x28 in front of `meta`, and its count behind
/// it. The renderer takes a sampler number in a register from it.
#[test]
fn a_render_of_27_3_1_names_its_sampler_heap() {
    let (mut asc, scene, seen) = gpu_with_render();
    let heaps = [
        (fuzzing::RUN_VERTEX + 0x580, 0x15_0020_0000, 5),
        (fuzzing::RUN_FRAGMENT + 0x8e4, 0x15_0020_4000, 6),
    ];
    for (meta, heap, count) in heaps {
        scene.kwrite64(meta - 0x28, heap);
        scene.kwrite32(meta - 0x20, count);
    }
    kick_both(&mut asc, &scene);
    assert_eq!(poll(&mut asc), vec![RX_DOORBELL]);
    let jobs = seen.0.lock().unwrap().clone();
    let named: Vec<_> = jobs
        .iter()
        .map(|j| (j.sampler_heap, j.sampler_count))
        .collect();
    assert_eq!(named, heaps.map(|(_, heap, count)| (heap, count)));
    let render = jobs[1].fragment.unwrap();
    assert_eq!((render.sampler_heap, render.sampler_count), named[1]);
}

/// The guest is hostile input: a slot, a microsequence, an operation or a
/// queue that does not fit is refused by name. A job whose stamps are known gives
/// the error event of 27.3.1, and any other gives none.
#[test]
fn a_job_of_27_3_1_that_does_not_fit_is_refused_by_name() {
    type Break = fn(&Scene);
    let cases: [(&str, bool, Break); 6] = [
        ("names stamp slot 128", false, |s| {
            s.kwrite32(fuzzing::RUN_VERTEX + 0x580 + 0x18, 128)
        }),
        ("with a microsequence of 16385 bytes", true, |s| {
            s.kwrite32(fuzzing::RUN_VERTEX + 0x474, 0x4001)
        }),
        // The start operation of a vertex job at 13.5.
        ("operation 0x22 at", true, |s| {
            s.kwrite32(fuzzing::VTX_MICROSEQ, 0x22)
        }),
        ("an empty operation at", true, |s| {
            s.kwrite32(fuzzing::VTX_MICROSEQ, 0)
        }),
        ("a start operation of pipe 1", true, |s| {
            let size = s.kread32(fuzzing::RUN_FRAGMENT + 0x1c);
            s.kwrite64(fuzzing::RUN_VERTEX + 0x46c, fuzzing::FRAG_MICROSEQ);
            s.kwrite32(fuzzing::RUN_VERTEX + 0x474, size);
        }),
        ("with a ring of 65537", false, |s| {
            s.kwrite32(fuzzing::VTX_RING_STATE + 0x50, 0x1_0001)
        }),
    ];
    for (why, told, damage) in cases {
        let (mut asc, scene, seen) = gpu_with_render();
        damage(&scene);
        kick_both(&mut asc, &scene);
        let rings = if told { vec![RX_DOORBELL] } else { vec![] };
        assert_eq!(poll(&mut asc), rings, "{why}");
        assert_eq!(logged(&mut asc, why), 1, "{why}");
        assert!(seen.0.lock().unwrap().is_empty(), "{why}");
        let events = fuzzing::ring_state(fuzzing::EVENT) + 0x20;
        assert_eq!(scene.kread32(events), u32::from(told), "{why}");
        if told {
            let value = fuzzing::VTX_VALUE;
            let error = [7, 1, pipe::VERTEX, fuzzing::VTX_SLOT, value];
            assert_eq!(event_words(&scene, 0), error, "{why}");
        }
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

/// G2400 (card #3597), mark TR: a command of type 5 ahead of a vertex job is
/// done without an effect, and the job runs. On a queue of another pipe it is
/// refused by name.
#[test]
fn a_command_of_the_tilers_buffer_is_done_ahead_of_a_vertex_job() {
    let (mut asc, scene, seen) = gpu_with_render();
    scene.kwrite32(fuzzing::INIT_BUFFER, 5);
    kick(&scene, pipe::VERTEX, fuzzing::VTX_INFO, fuzzing::VTX_SLOT);
    send(&mut asc, EP_DOORBELL, PIPE_DOORBELL);
    assert_eq!(poll(&mut asc), vec![RX_DOORBELL]);
    let jobs: Vec<_> = seen.0.lock().unwrap().iter().map(|j| j.pipe).collect();
    assert_eq!(jobs, [pipe::VERTEX]);
    let (stamp, fw_stamp) = stamps(fuzzing::VTX_SLOT);
    for at in [stamp, fw_stamp] {
        assert_eq!(scene.kread32(at), fuzzing::VTX_VALUE);
    }
    assert_eq!(logged(&mut asc, "a command of type"), 0);

    let (mut asc, scene, _) = gpu_with_render();
    scene.kwrite32(fuzzing::BARRIER, 5);
    kick(
        &scene,
        pipe::FRAGMENT,
        fuzzing::FRAG_INFO,
        fuzzing::FRAG_SLOT,
    );
    send(&mut asc, EP_DOORBELL, PIPE_DOORBELL | 1);
    poll(&mut asc);
    assert_eq!(logged(&mut asc, "a command of type 5"), 1);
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

#[derive(Clone, Default)]
struct RefusesTheFirst(Arc<Mutex<Vec<u32>>>);
impl Renderer for RefusesTheFirst {
    fn run(&mut self, job: &Job, _: &mut UserVm) -> Result<(), RenderError> {
        let mut ran = self.0.lock().unwrap();
        ran.push(job.pipe);
        match ran.len() {
            1 => Err(RenderError::Refused("made up".into())),
            _ => Ok(()),
        }
    }
}

/// G2273 (card #3581): a job that the renderer refuses gives the error event,
/// its queue waits and the job of another queue runs. The driver's recovery
/// takes the job off its queue, whose next job runs. The reason stays in the
/// log.
#[test]
fn a_refused_job_of_27_3_1_costs_no_job_but_itself() {
    let renderer = RefusesTheFirst::default();
    let ran = || renderer.0.lock().unwrap().clone();
    let (mut asc, scene, _) = gpu_with_render();
    let gpu = asc.agx_function().unwrap();
    gpu.hardware().renderer = Box::new(renderer.clone());
    let (info, slot, value) = (fuzzing::VTX_INFO, fuzzing::VTX_SLOT, fuzzing::VTX_VALUE);
    compute_for_vertex(&scene, 1);
    kick(&scene, pipe::COMPUTE, info, slot);
    send(&mut asc, EP_DOORBELL, PIPE_DOORBELL | 2);
    assert_eq!(poll(&mut asc), vec![RX_DOORBELL]);
    assert_eq!(event_words(&scene, 0), [7, 1, pipe::COMPUTE, slot, value]);
    assert_eq!(logged(&mut asc, "the renderer: made up"), 1);
    let (stamp, _) = stamps(slot);
    assert_ne!(scene.kread32(stamp), value);

    // Another queue, whose barrier waits for nothing.
    let done = scene.kread32(stamps(fuzzing::FRAG_SLOT).1);
    scene.kwrite64(fuzzing::BARRIER + 0x04, stamps(fuzzing::FRAG_SLOT).1);
    scene.kwrite32(fuzzing::BARRIER + 0x14, done);
    let other = (fuzzing::FRAG_INFO, fuzzing::FRAG_SLOT);
    kick(&scene, pipe::FRAGMENT, other.0, other.1);
    send(&mut asc, EP_DOORBELL, PIPE_DOORBELL | 1);
    // The error event stops no other queue.
    assert_eq!(halts(&scene), (0, 0, 0));
    assert_eq!(ran(), [pipe::COMPUTE, pipe::FRAGMENT]);
    assert_eq!(scene.kread32(stamps(other.1).0), fuzzing::FRAG_VALUE);

    // The failed job is off its queue, and the same command runs again as the
    // next one.
    let ring = fuzzing::VTX_RING;
    let state = fuzzing::VTX_RING_STATE;
    let at = scene.kread32(state + 0x30);
    let command = scene.kread64(ring + 8 * u64::from(at));
    scene.kwrite64(ring + 8 * u64::from(at + 1), command);
    scene.kwrite32(state + 0x40, at + 2);
    recover(&mut asc, &scene, pipe::COMPUTE, info, value);
    assert_eq!(ran(), [pipe::COMPUTE, pipe::FRAGMENT, pipe::COMPUTE]);
    assert_eq!(scene.kread32(stamp), value);
    assert_eq!(scene.kread32(state + 0x30), at + 2);
    assert!(asc.agx_function().unwrap().state().queues.idle());
}

/// G2273 (card #3581): the driver of 27.3.1 asks for a halt with its own
/// message when a job runs too long. The compute job is stopped and gives the
/// error event, the halt is counted before the write of the message ends, and
/// the job of another
/// queue runs.
#[test]
fn a_slow_job_of_27_3_1_is_stopped_and_the_next_one_runs() {
    #[derive(Clone, Default)]
    struct Endless(Arc<Mutex<(Stop, Vec<u32>)>>);
    impl Renderer for Endless {
        fn run(&mut self, job: &Job, _: &mut UserVm) -> Result<(), RenderError> {
            let (stop, first) = {
                let mut this = self.0.lock().unwrap();
                this.1.push(job.pipe);
                (this.0.clone(), this.1.len() == 1)
            };
            while first && !stop.load(Ordering::SeqCst) {
                std::thread::sleep(std::time::Duration::from_micros(100));
            }
            if first {
                return Err(RenderError::Stopped("the test's".into()));
            }
            Ok(())
        }
        fn stop_by(&mut self, stop: Stop) {
            self.0.lock().unwrap().0 = stop;
        }
    }
    let renderer = Endless::default();
    let ran = || renderer.0.lock().unwrap().1.clone();
    let (mut asc, scene, _) = gpu_with_render();
    let gpu = asc.agx_function().unwrap();
    gpu.hardware().renderer = Box::new(renderer.clone());
    gpu.hand_stop();
    gpu.set_thread(RenderThread::start(|| true).unwrap());
    let (info, slot, value) = (fuzzing::VTX_INFO, fuzzing::VTX_SLOT, fuzzing::VTX_VALUE);
    compute_for_vertex(&scene, 1);
    kick(&scene, pipe::COMPUTE, info, slot);
    send(&mut asc, EP_DOORBELL, PIPE_DOORBELL | 2);
    assert_eq!(halts(&scene), (0, 0, 0));
    send(&mut asc, EP_DOORBELL, 0x86 << MSG_SHIFT);
    // The job is over, so the driver finds no stop, and the error event tells
    // it the rest.
    assert_eq!(halts(&scene), (1, 0, 0));
    assert_eq!(event_words(&scene, 0), [7, 1, pipe::COMPUTE, slot, value]);

    let done = scene.kread32(stamps(fuzzing::FRAG_SLOT).1);
    scene.kwrite64(fuzzing::BARRIER + 0x04, stamps(fuzzing::FRAG_SLOT).1);
    scene.kwrite32(fuzzing::BARRIER + 0x14, done);
    recover(&mut asc, &scene, pipe::COMPUTE, info, value);
    assert_eq!(scene.kread32(stamps(slot).0), value);
    // The count is one more than the number of the request, which stays when no
    // stop came of the last one.
    send(&mut asc, EP_DOORBELL, 0x86 << MSG_SHIFT);
    assert_eq!(halts(&scene), (1, 1, 1));
    restart(&mut asc, &scene);
    send(&mut asc, EP_DOORBELL, 0x86 << MSG_SHIFT | 1);
    assert_eq!(halts(&scene), (2, 1, 1));
    restart(&mut asc, &scene);
    kick(
        &scene,
        pipe::FRAGMENT,
        fuzzing::FRAG_INFO,
        fuzzing::FRAG_SLOT,
    );
    send(&mut asc, EP_DOORBELL, PIPE_DOORBELL | 1);
    asc.agx_function().unwrap().drain();
    assert_eq!(ran(), [pipe::COMPUTE, pipe::FRAGMENT]);
}

/// Stop G1410 (card #3673): a render of 27.3.1 that goes on after the driver's
/// request is stopped [`HALT_RENDER_NS`] later. It gives the error event, and the
/// count answers the request with no stop in stages. A render that ends before
/// that limit is not stopped.
#[test]
fn a_halt_request_of_27_3_1_stops_a_render_that_goes_on() {
    /// The render runs until it is stopped, or until the test lets it end.
    #[derive(Clone, Default)]
    struct Render(Arc<Mutex<(Stop, bool, u32)>>);
    impl Renderer for Render {
        fn run(&mut self, _: &Job, _: &mut UserVm) -> Result<(), RenderError> {
            self.0.lock().unwrap().2 += 1;
            let start = std::time::Instant::now();
            loop {
                let (stop, ends, _) = self.0.lock().unwrap().clone();
                if stop.load(Ordering::SeqCst) {
                    return Err(RenderError::Stopped("the test's".into()));
                }
                if ends || start.elapsed() > thread::NOBODY_STOPS {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_micros(100));
            }
        }
        fn stop_by(&mut self, stop: Stop) {
            self.0.lock().unwrap().0 = stop;
        }
    }
    const REQUEST: u64 = 5_000_000_000;
    for ends in [false, true] {
        let renderer = Render::default();
        let (mut asc, scene, _) = gpu_with_render();
        let now = Arc::new(AtomicU64::new(0));
        let clock = now.clone();
        let firmware = asc.agx_function().unwrap();
        firmware.hardware().renderer = Box::new(renderer.clone());
        firmware.hand_stop();
        firmware.set_call_clock(Arc::new(move || clock.load(Ordering::SeqCst)));
        let gpu = Arc::new(parking_lot::Mutex::new(asc));
        Asc::render_on_a_thread(&gpu).unwrap();
        let (slot, value) = (fuzzing::VTX_SLOT, fuzzing::VTX_VALUE);
        kick(&scene, pipe::VERTEX, fuzzing::VTX_INFO, slot);
        send(&mut gpu.lock(), EP_DOORBELL, PIPE_DOORBELL);
        eventually("the render runs", || renderer.0.lock().unwrap().2 == 1);
        now.store(REQUEST, Ordering::SeqCst);
        send(&mut gpu.lock(), EP_DOORBELL, 0x86 << MSG_SHIFT | 6);
        now.store(REQUEST + HALT_RENDER_NS - 1, Ordering::SeqCst);
        gpu.lock().poll_firmware();
        assert_eq!(halts(&scene), (0, 0, 0), "within the limit");
        if ends {
            renderer.0.lock().unwrap().1 = true;
            eventually("the request has its answer", || halts(&scene) == (7, 0, 0));
            assert_eq!(scene.kread32(stamps(slot).0), value);
            continue;
        }
        now.store(REQUEST + HALT_RENDER_NS, Ordering::SeqCst);
        gpu.lock().poll_firmware();
        eventually("the request has its answer", || halts(&scene) == (7, 0, 0));
        assert_eq!(event_words(&scene, 0), [7, 1, pipe::VERTEX, slot, value]);
        recover(
            &mut gpu.lock(),
            &scene,
            pipe::VERTEX,
            fuzzing::VTX_INFO,
            value,
        );
        assert_eq!(scene.kread32(stamps(slot).0), value);
    }
}

type Gpu = Arc<parking_lot::Mutex<Asc>>;

const LONG: Duration = Duration::from_secs(10);

/// A renderer whose jobs say their pipe and end at the word of the test.
struct Gated(Sender<u32>, Receiver<()>);

impl Renderer for Gated {
    fn run(&mut self, job: &Job, _: &mut UserVm) -> Result<(), RenderError> {
        self.0.send(job.pipe).unwrap();
        self.1.recv().unwrap();
        Ok(())
    }
}

/// The GPU on its render thread, with the vertex job of the render in a
/// [`Gated`] renderer and the fragment job behind it.
fn gated_render() -> (Gpu, Scene, Receiver<u32>, Sender<()>) {
    let (mut asc, scene, _) = gpu_with_render();
    let (enter, entered) = channel();
    let (release, released) = channel();
    let firmware = asc.agx_function().unwrap();
    firmware.hardware().renderer = Box::new(Gated(enter, released));
    let gpu = Arc::new(parking_lot::Mutex::new(asc));
    Asc::render_on_a_thread(&gpu).unwrap();
    kick_both(&mut gpu.lock(), &scene);
    assert_eq!(entered.recv_timeout(LONG), Ok(pipe::VERTEX));
    (gpu, scene, entered, release)
}

/// Whether a vCPU that does `call` on the GPU goes on while the job in the air
/// runs.
fn goes_on(gpu: &Gpu, call: impl FnOnce(&mut Asc) + Send + 'static) -> bool {
    let (over, vcpu) = channel();
    let gpu = gpu.clone();
    std::thread::spawn(move || {
        call(&mut gpu.lock());
        let _ = over.send(());
    });
    vcpu.recv_timeout(LONG / 5).is_ok()
}

fn eventually(what: &str, mut is: impl FnMut() -> bool) {
    let started = std::time::Instant::now();
    while !is() {
        assert!(started.elapsed() < LONG, "{what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// G2402 (card #3602): the vCPU that asks for a halt goes on while a render
/// runs, and another vCPU still gets at the mailbox. The end of that render
/// answers the request, and not the end of the jobs behind it, of which the
/// guest makes new ones all the time.
#[test]
fn a_halt_request_of_27_3_1_does_not_hold_a_vcpu_for_the_length_of_a_render() {
    let (gpu, scene, entered, release) = gated_render();
    let went_on = [0x86 << MSG_SHIFT | 6, PIPE_DOORBELL]
        .map(|message| goes_on(&gpu, move |asc| send(asc, EP_DOORBELL, message)));
    let before = halts(&scene);
    release.send(()).unwrap();
    // The job behind it runs: the answer is there already.
    let next = entered.recv_timeout(LONG);
    let after = halts(&scene);
    release.send(()).unwrap();
    assert_eq!(went_on, [true, true], "a vCPU waits for the render");
    assert_eq!(before, (0, 0, 0), "the render still runs");
    assert_eq!(next, Ok(pipe::FRAGMENT));
    assert_eq!(after, (7, 0, 0));
    eventually("the second render ends", || {
        scene.kread32(stamps(fuzzing::FRAG_SLOT).0) == fuzzing::FRAG_VALUE
    });
}

/// Card #3602: the vCPU that ends a context goes on while a render of that
/// context runs. The message stays in the channel until the jobs of the context
/// are over, the ready ones too, and then the driver finds it taken.
///
/// The message and its offsets are those of the tables `initdata.rs` and
/// `jobs.rs` have for 27.3.1.
#[test]
fn a_destroyed_context_of_27_3_1_does_not_hold_a_vcpu_for_the_length_of_a_render() {
    const CONTEXT: u64 = KVA + 0xe_0000;
    let (gpu, scene, entered, release) = gated_render();
    for info in [fuzzing::VTX_INFO, fuzzing::FRAG_INFO] {
        scene.kwrite64(info + 0x7c, CONTEXT);
    }
    let ring = fuzzing::ring_messages(fuzzing::DEVICE_CONTROL);
    let state = fuzzing::ring_state(fuzzing::DEVICE_CONTROL);
    let at = scene.kread32(state + 0x20);
    let taken = || scene.kread32(state) != at;
    scene.kwrite64(ring + u64::from(at) * 0x40 + 0x0c, CONTEXT);
    put_device_control_27(&scene.memory, [0x13, 0, 0x00ff_ff02]);
    let went_on = goes_on(&gpu, |asc| {
        send(asc, EP_DOORBELL, 0x84 << MSG_SHIFT | DOORBELL_DEVCTRL)
    });
    let during_the_first = taken();
    release.send(()).unwrap();
    let next = entered.recv_timeout(LONG);
    let during_the_second = taken();
    release.send(()).unwrap();
    assert!(went_on, "a vCPU waits for the render");
    assert_eq!(next, Ok(pipe::FRAGMENT));
    assert_eq!((during_the_first, during_the_second), (false, false));
    eventually("the message is taken", taken);
    assert_eq!(
        scene.kread32(stamps(fuzzing::FRAG_SLOT).0),
        fuzzing::FRAG_VALUE
    );
}

/// Card #3581: a halt request with no job in the air stops the firmware in two
/// stages. The driver restarts a queue in the stop by itself: it completes its
/// jobs, empties its ring and sends no `RecoverChannel`.
#[test]
fn a_halt_of_27_3_1_with_no_job_ends_by_the_drivers_word() {
    let renderer = RefusesTheFirst::default();
    let ran = || renderer.0.lock().unwrap().clone();
    let (mut asc, scene, _) = gpu_with_render();
    let gpu = asc.agx_function().unwrap();
    gpu.hardware().renderer = Box::new(renderer.clone());
    let (info, slot) = (fuzzing::VTX_INFO, fuzzing::VTX_SLOT);
    compute_for_vertex(&scene, 1);
    kick(&scene, pipe::COMPUTE, info, slot);
    send(&mut asc, EP_DOORBELL, PIPE_DOORBELL | 2);
    assert_eq!(ran(), [pipe::COMPUTE]);
    send(&mut asc, EP_DOORBELL, 0x86 << MSG_SHIFT);
    assert_eq!(halts(&scene), (1, 1, 1));

    // A kick does not end the stop.
    let done = scene.kread32(stamps(fuzzing::FRAG_SLOT).1);
    scene.kwrite64(fuzzing::BARRIER + 0x04, stamps(fuzzing::FRAG_SLOT).1);
    scene.kwrite32(fuzzing::BARRIER + 0x14, done);
    let other = (fuzzing::FRAG_INFO, fuzzing::FRAG_SLOT);
    kick(&scene, pipe::FRAGMENT, other.0, other.1);
    send(&mut asc, EP_DOORBELL, PIPE_DOORBELL | 1);
    assert_eq!(ran(), [pipe::COMPUTE]);
    let state = fuzzing::VTX_RING_STATE;
    for word in [0x00, 0x30, 0x40] {
        scene.kwrite32(state + word, 0);
    }
    restart(&mut asc, &scene);
    assert_eq!(halts(&scene), (1, 0, 0));
    assert_eq!(ran(), [pipe::COMPUTE, pipe::FRAGMENT]);

    // The restarted queue takes the next job.
    scene.kwrite32(state + 0x40, 1);
    kick(&scene, pipe::COMPUTE, info, slot);
    send(&mut asc, EP_DOORBELL, PIPE_DOORBELL | 2);
    assert_eq!(ran(), [pipe::COMPUTE, pipe::FRAGMENT, pipe::COMPUTE]);
    assert!(asc.agx_function().unwrap().state().queues.idle());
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

/// Card #3602: the vCPU that sends the firmware to sleep goes on while a render
/// runs. The acknowledgement and the answer to the driver's request come after
/// the last ready job.
#[test]
fn a_sleep_of_27_3_1_does_not_hold_a_vcpu_for_the_length_of_a_render() {
    let (gpu, scene, entered, release) = gated_render();
    let request = &initdata::Version::V27_3.table().sleep_request;
    let structure = fuzzing::FW_STATUS + 0x100;
    scene.kwrite64(fuzzing::INIT + request.structure, structure);
    scene.kwrite32(structure + request.word, 1);
    let asked = || scene.kread32(structure + request.word);
    let idle = |kind| with_kind(kind, u64::from(PWR_IDLE));
    send(&mut gpu.lock(), EP_MGMT, idle(MGMT_SET_AP_PWR_STATE));
    poll(&mut gpu.lock());
    let went_on = goes_on(&gpu, move |asc| {
        send(asc, EP_MGMT, idle(MGMT_SET_IOP_PWR_STATE))
    });
    assert!(went_on, "a vCPU waits for the render");
    let during_the_first = (poll(&mut gpu.lock()), asked());
    release.send(()).unwrap();
    let next = entered.recv_timeout(LONG);
    let during_the_second = (poll(&mut gpu.lock()), asked());
    release.send(()).unwrap();
    assert_eq!(next, Ok(pipe::FRAGMENT));
    assert_eq!(during_the_first, (vec![], 1));
    assert_eq!(during_the_second, (vec![], 1));
    eventually("the request is answered", || asked() == 0);
    let ack = (EP_MGMT, idle(MGMT_SET_IOP_PWR_STATE_ACK));
    assert!(poll(&mut gpu.lock()).contains(&ack));
    assert_eq!(
        scene.kread32(stamps(fuzzing::FRAG_SLOT).0),
        fuzzing::FRAG_VALUE
    );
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

/// A renderer whose first render waits for a pipeline of the host.
struct Waits(Sender<u32>, Option<queue::Built>);

impl Renderer for Waits {
    fn run(&mut self, job: &Job, _: &mut UserVm) -> Result<(), RenderError> {
        self.0.send(job.pipe).unwrap();
        match self.1.take_if(|_| job.pipe == pipe::FRAGMENT) {
            Some(built) => Err(RenderError::Builds(built)),
            None => Ok(()),
        }
    }
}

/// G2670 (card #3645): the driver asks for a halt because a render that waits
/// for a pipeline of the host takes long. The end of that render answers it, as
/// it answers that of a render in the air, and no stop in stages comes, after
/// which the driver would empty every queue.
#[test]
fn a_halt_request_of_27_3_1_waits_for_the_render_that_waits_for_a_pipeline() {
    let (mut asc, scene, _) = gpu_with_render();
    let (enter, entered) = channel();
    let built = queue::Built::default();
    let firmware = asc.agx_function().unwrap();
    firmware.hardware().renderer = Box::new(Waits(enter, Some(built.clone())));
    let gpu = Arc::new(parking_lot::Mutex::new(asc));
    Asc::render_on_a_thread(&gpu).unwrap();
    kick_both(&mut gpu.lock(), &scene);
    for pipe in [pipe::VERTEX, pipe::FRAGMENT] {
        assert_eq!(entered.recv_timeout(LONG), Ok(pipe));
    }
    eventually("the render is back in its queue", || {
        gpu.lock().agx_function().unwrap().state().queues.builds()
    });
    send(&mut gpu.lock(), EP_DOORBELL, 0x86 << MSG_SHIFT | 6);
    gpu.lock().poll_firmware();
    assert_eq!(halts(&scene), (0, 0, 0), "the render is not over");
    built.over();
    gpu.lock().poll_firmware();
    assert_eq!(entered.recv_timeout(LONG), Ok(pipe::FRAGMENT));
    eventually("the render ends", || {
        scene.kread32(stamps(fuzzing::FRAG_SLOT).0) == fuzzing::FRAG_VALUE
    });
    eventually("the request has its answer", || halts(&scene) == (7, 0, 0));
}

/// A renderer whose renders all wait for a pipeline that is never there.
struct Never(Sender<u32>);

impl Renderer for Never {
    fn run(&mut self, job: &Job, _: &mut UserVm) -> Result<(), RenderError> {
        self.0.send(job.pipe).unwrap();
        match job.pipe {
            pipe::FRAGMENT => Err(RenderError::Builds(queue::Built::default())),
            _ => Ok(()),
        }
    }
}

/// G2675 (card #3645): the build of a pipeline takes longer than the driver
/// waits for the answer to its request. The render fails as late then, and its
/// end answers. Without a limit the guest panicked.
#[test]
fn a_halt_request_of_27_3_1_waits_for_a_pipeline_no_longer_than_its_limit() {
    let (mut asc, scene, _) = gpu_with_render();
    let (enter, entered) = channel();
    let now = Arc::new(AtomicU64::new(0));
    let firmware = asc.agx_function().unwrap();
    firmware.hardware().renderer = Box::new(Never(enter));
    let clock = now.clone();
    firmware.set_call_clock(Arc::new(move || clock.load(Ordering::SeqCst)));
    let gpu = Arc::new(parking_lot::Mutex::new(asc));
    Asc::render_on_a_thread(&gpu).unwrap();
    kick_both(&mut gpu.lock(), &scene);
    for pipe in [pipe::VERTEX, pipe::FRAGMENT] {
        assert_eq!(entered.recv_timeout(LONG), Ok(pipe));
    }
    eventually("the render is back in its queue", || {
        gpu.lock().agx_function().unwrap().state().queues.builds()
    });
    now.store(5_000_000_000, Ordering::SeqCst);
    send(&mut gpu.lock(), EP_DOORBELL, 0x86 << MSG_SHIFT | 6);
    now.store(9_999_999_999, Ordering::SeqCst);
    gpu.lock().poll_firmware();
    assert_eq!(halts(&scene), (0, 0, 0), "within the limit");
    now.store(10_000_000_000, Ordering::SeqCst);
    gpu.lock().poll_firmware();
    assert_eq!(entered.recv_timeout(LONG), Ok(pipe::FRAGMENT));
    eventually("the request has its answer", || halts(&scene).0 == 7);
    assert!(!gpu.lock().agx_function().unwrap().state().queues.builds());
}
