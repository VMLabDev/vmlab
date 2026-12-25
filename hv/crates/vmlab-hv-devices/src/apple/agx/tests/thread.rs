//! Card #3182: the renderer on a thread of its own, beside the vCPUs. Each
//! rule of the module comment of `agx.rs`, with a renderer that says when a
//! job starts and waits for the test before it ends.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use super::*;
use crate::apple::agx::queue::{Stream, queue_info};

type Gpu = Arc<parking_lot::Mutex<Asc>>;
type End = Box<dyn FnMut(&Job, &mut UserVm) + Send>;

/// A renderer whose job ends as the test says, after `end`.
struct Stepped {
    entered: Sender<Job>,
    release: Receiver<Result<(), RenderError>>,
    end: End,
}

impl Renderer for Stepped {
    fn run(&mut self, job: &Job, users: &mut UserVm) -> Result<(), RenderError> {
        self.entered.send(job.clone()).unwrap();
        let result = self.release.recv().unwrap();
        (self.end)(job, users);
        result
    }
}

/// The GPU of [`gpu_with`] on the render thread, and the test's side of its
/// jobs.
///
/// The release is dropped first: a test that fails ends the job, for which the
/// end of the GPU waits.
struct Beside {
    release: Sender<Result<(), RenderError>>,
    gpu: Gpu,
    scene: Scene,
    entered: Mutex<Receiver<Job>>,
}

fn ticking() -> Clock {
    let ticks = Arc::new(std::sync::atomic::AtomicU64::new(0));
    Arc::new(move || ticks.fetch_add(1000, Ordering::SeqCst) + 1000)
}

/// The GPU with `renderer`, on the render thread when `beside`.
fn gpu_on(renderer: Box<dyn Renderer>, beside: bool) -> (Gpu, Scene) {
    let (asc, scene) = gpu_with(renderer, ticking());
    let gpu = Arc::new(parking_lot::Mutex::new(asc));
    if beside {
        Asc::render_on_a_thread(&gpu).unwrap();
    }
    (gpu, scene)
}

fn beside(end: End) -> Beside {
    let (enter, entered) = channel();
    let (release, released) = channel();
    let renderer = Stepped {
        entered: enter,
        release: released,
        end,
    };
    let (gpu, scene) = gpu_on(Box::new(renderer), true);
    Beside {
        gpu,
        scene,
        entered: Mutex::new(entered),
        release,
    }
}

fn eventually(what: &str, mut is: impl FnMut() -> bool) {
    let started = Instant::now();
    while !is() {
        assert!(started.elapsed() < Duration::from_secs(10), "{what}");
        std::thread::sleep(Duration::from_micros(200));
    }
}

/// Long enough for a thread that does not wait to show it.
const A_WHILE: Duration = Duration::from_millis(50);

fn idle(gpu: &Gpu) -> bool {
    let mut gpu = gpu.lock();
    let firmware = gpu.agx_function().unwrap();
    !firmware.flying() && firmware.state().queues.idle()
}

impl Beside {
    /// The next job that the renderer starts.
    fn next_job(&self) -> Job {
        let entered = self.entered.lock().unwrap();
        entered.recv_timeout(Duration::from_secs(10)).unwrap()
    }

    fn no_job(&self) -> bool {
        self.entered.lock().unwrap().try_recv().is_err()
    }

    fn kick(&self, pipe: u32, wptr: u32) {
        let (info, slot) = match pipe {
            pipe::VERTEX => (fuzzing::VTX_INFO, fuzzing::VTX_SLOT),
            _ => (fuzzing::FRAG_INFO, fuzzing::FRAG_SLOT),
        };
        let which = self.scene.kick(pipe, info, wptr, slot);
        doorbell(&mut self.gpu.lock(), which);
    }

    /// Kick the vertex queue and wait until its job is in the renderer.
    fn vertex_flies(&self) {
        self.kick(pipe::VERTEX, 2);
        assert_eq!(self.next_job().pipe, pipe::VERTEX);
    }

    fn end_job(&self) {
        self.release.send(Ok(())).unwrap();
    }

    fn vertex_stamp(&self) -> u32 {
        stamp(&self.scene, fuzzing::STAMPS, fuzzing::VTX_SLOT)
    }

    /// `f` on the GPU from another thread: `f` waits for the job in the air,
    /// and what `then` says holds when it returned.
    fn waits_for_the_job(&self, f: impl FnOnce(&mut Asc) + Send, then: impl FnOnce(&Self)) {
        let over = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                f(&mut self.gpu.lock());
                over.store(true, Ordering::SeqCst);
            });
            std::thread::sleep(A_WHILE);
            assert!(!over.load(Ordering::SeqCst), "it did not wait for the job");
            self.end_job();
        });
        then(self);
    }
}

const NOT_YET: u32 = fuzzing::VTX_SLOT << 24;

fn nothing() -> End {
    Box::new(|_, _| ())
}

/// GD36: the doorbell write returns while the job runs. Then no stamp, no
/// event and no done pointer is there, and the handoff names the context of
/// the job with its lock held.
#[test]
fn a_doorbell_returns_while_its_job_runs_and_the_guest_hears_nothing() {
    let t = beside(nothing());
    t.vertex_flies();
    assert_eq!(poll(&mut t.gpu.lock()), vec![]);
    assert_eq!(t.vertex_stamp(), NOT_YET);
    assert_eq!(stamp(&t.scene, fuzzing::FW_STAMPS, fuzzing::VTX_SLOT), 0);
    assert_eq!(event(&t.scene, 0), (0, [0; 4]));
    // The InitBuffer before the job is done, the job is not.
    let done = || {
        t.scene
            .kread32(fuzzing::VTX_RING_STATE + queue_info::GPU_DONEPTR)
    };
    assert_eq!(done(), 1);
    let handoff = Handoff::new(&t.scene.memory, REGIONS.handoff);
    assert_eq!(handoff.current_slot(), fuzzing::VM_SLOT);
    let lock: u8 = t
        .scene
        .memory
        .read_obj(GuestAddress(REGIONS.handoff + uat::handoff::LOCK_FW))
        .unwrap();
    assert_eq!(lock, 1);
    t.end_job();
    eventually("the job ends with no call of a vCPU", || {
        event(&t.scene, 0).0 == event_msg::FLAG
    });
    eventually("the queue is empty", || idle(&t.gpu));
    assert_eq!(poll(&mut t.gpu.lock()), vec![RX_DOORBELL]);
    assert_eq!((t.vertex_stamp(), done()), (fuzzing::VTX_VALUE, 2));
    assert_eq!(handoff.current_slot(), 0);
}

/// The guest gets the end of a job after all writes of the job: a vCPU that
/// waits for the stamp finds the whole attachment written.
#[test]
fn the_stamp_of_a_job_comes_after_every_write_of_the_job() {
    let bytes = |fill: u8| vec![fill; fuzzing::ATTACHMENT_SIZE as usize];
    let t = beside(Box::new(move |job, users| {
        for part in bytes(0x5a).chunks(0x100).enumerate() {
            let at = fuzzing::ATTACHMENT + 0x100 * part.0 as u64;
            users.write(job.vm_slot, at, part.1).unwrap();
            std::thread::sleep(Duration::from_micros(100));
        }
    }));
    t.vertex_flies();
    std::thread::scope(|scope| {
        let memory = t.scene.memory.clone();
        let vcpu = scope.spawn(move || {
            let stamp = phys(fuzzing::STAMPS + 4 * u64::from(fuzzing::VTX_SLOT));
            let started = Instant::now();
            while memory
                .load::<u32>(GuestAddress(stamp), Ordering::SeqCst)
                .unwrap()
                != fuzzing::VTX_VALUE
            {
                assert!(started.elapsed() < Duration::from_secs(30));
                std::hint::spin_loop();
            }
            let mut now = bytes(0);
            memory
                .read_slice(
                    &mut now,
                    GuestAddress(fuzzing::user_phys(fuzzing::ATTACHMENT)),
                )
                .unwrap();
            now
        });
        t.end_job();
        assert!(vcpu.join().unwrap() == bytes(0x5a), "a write came late");
    });
}

/// One job at a time, in the order of the queues: a second doorbell during a
/// job starts nothing, and the jobs, the stamps and the pointers are those of
/// a renderer that runs in place.
#[test]
fn a_doorbell_during_a_job_starts_nothing_and_the_order_stays() {
    let t = beside(nothing());
    t.vertex_flies();
    t.kick(pipe::FRAGMENT, 2);
    doorbell(&mut t.gpu.lock(), DOORBELL_KICKFW);
    std::thread::sleep(A_WHILE);
    assert!(t.no_job(), "a second job runs");
    t.end_job();
    assert_eq!(t.next_job().pipe, pipe::FRAGMENT);
    assert_eq!(
        stamp(&t.scene, fuzzing::STAMPS, fuzzing::FRAG_SLOT),
        fuzzing::FRAG_SLOT << 24
    );
    t.end_job();
    eventually("both jobs end", || idle(&t.gpu));

    // Several commands in each queue, both ways.
    let run = |beside: bool| {
        let seen = Seen::default();
        let (gpu, scene) = gpu_on(Box::new(seen.clone()), beside);
        for n in 2..5 {
            scene.kwrite64(fuzzing::VTX_RING + 8 * n, fuzzing::RUN_VERTEX);
            scene.kwrite64(fuzzing::FRAG_RING + 8 * n, fuzzing::RUN_FRAGMENT);
        }
        for state in [fuzzing::VTX_RING_STATE, fuzzing::FRAG_RING_STATE] {
            scene.kwrite32(state + queue_info::CPU_WPTR, 5);
        }
        // The fragment queue is the first of the walk and waits at its barrier
        // for the first vertex job. When that ends, the walk goes on with the
        // vertex queue.
        let which = scene.kick(pipe::FRAGMENT, fuzzing::FRAG_INFO, 5, fuzzing::FRAG_SLOT);
        doorbell(&mut gpu.lock(), which);
        let which = scene.kick(pipe::VERTEX, fuzzing::VTX_INFO, 5, fuzzing::VTX_SLOT);
        doorbell(&mut gpu.lock(), which);
        eventually("every job ends", || idle(&gpu));
        let order: Vec<u32> = seen.0.lock().unwrap().iter().map(|j| j.pipe).collect();
        let pointers = [fuzzing::VTX_RING_STATE, fuzzing::FRAG_RING_STATE]
            .map(|state| scene.kread32(state + queue_info::GPU_DONEPTR));
        let jobs = gpu.lock().agx_function().unwrap().state().queues.jobs;
        (order, pointers, jobs)
    };
    let in_place = run(false);
    let order = [[pipe::VERTEX; 4], [pipe::FRAGMENT; 4]].concat();
    assert_eq!(in_place.0, order);
    assert_eq!(run(true), in_place);
}

/// A change of the page tables by the guest during a job: the job keeps the
/// page that it had, a flush request of its context is answered when the job
/// is over, and the next job takes the new page, also without the request.
#[test]
fn a_page_that_moves_during_a_job_moves_for_the_next_job() {
    for flush in [true, false] {
        a_page_moves_during_a_job(flush);
    }
}

fn a_page_moves_during_a_job(flush: bool) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (moved, wait) = channel::<()>();
    let (has, translated) = channel::<()>();
    let t = beside({
        let seen = seen.clone();
        let mut first = true;
        Box::new(move |job, users| {
            let mut at = || users.translate(job.vm_slot, fuzzing::ATTACHMENT).unwrap();
            let before = at();
            if std::mem::take(&mut first) {
                has.send(()).unwrap();
                wait.recv().unwrap();
            }
            seen.lock().unwrap().push((before, at()));
        })
    });
    let old = fuzzing::user_phys(fuzzing::ATTACHMENT);
    let new = RAM + 0x80_0000;
    t.vertex_flies();
    t.end_job();
    // Dropped before the GPU, whose end waits for the job.
    let moved = moved;
    translated.recv().unwrap();
    t.scene
        .memory
        .write_obj(new | 3, GuestAddress(fuzzing::USER_L0 + 8))
        .unwrap();
    if flush {
        t.scene
            .request_flush(fuzzing::VM_SLOT, fuzzing::ATTACHMENT, 1);
        t.scene.request_flush(64, KVA, 4);
        send(&mut t.gpu.lock(), EP_DOORBELL, MSG_FWCTL << MSG_SHIFT);
        std::thread::sleep(A_WHILE);
        assert_eq!(
            t.scene.flush_state(fuzzing::VM_SLOT),
            uat::handoff::FLUSH_REQUESTED,
            "the flush is answered while the job uses the page"
        );
    }
    moved.send(()).unwrap();
    eventually("the job lands, and the flush after it", || {
        !flush
            || t.scene.flush_state(fuzzing::VM_SLOT) == uat::handoff::FLUSH_DONE
                && t.scene.flush_state(64) == uat::handoff::FLUSH_DONE
    });
    t.kick(pipe::FRAGMENT, 2);
    t.next_job();
    t.end_job();
    eventually("both jobs end", || idle(&t.gpu));
    assert_eq!(*seen.lock().unwrap(), [(old, old), (new, new)]);
}

/// A flush request of another context, or of the kernel's half, does not wait
/// for the job.
#[test]
fn a_flush_of_another_context_is_answered_during_a_job() {
    let t = beside(nothing());
    t.vertex_flies();
    t.scene.request_flush(7, fuzzing::ATTACHMENT, 1);
    t.scene.request_flush(64, KVA, 4);
    send(&mut t.gpu.lock(), EP_DOORBELL, MSG_FWCTL << MSG_SHIFT);
    assert_eq!(t.scene.flush_state(7), uat::handoff::FLUSH_DONE);
    assert_eq!(t.scene.flush_state(64), uat::handoff::FLUSH_DONE);
    t.end_job();
}

/// `DestroyContext` of the job's context stays in the channel until the job
/// is over, and a cache flush is taken at once.
#[test]
fn destroy_context_waits_for_the_job_of_its_context() {
    const CONTEXT: u64 = KVA + 0xe_0000;
    let t = beside(nothing());
    t.scene
        .kwrite64(fuzzing::VTX_INFO + queue_info::GPU_CONTEXT, CONTEXT);
    t.vertex_flies();
    let destroy = |ctx: u8| {
        let wptr = put_device_control_with(
            &t.scene.memory,
            device_control::DESTROY_CONTEXT,
            &[
                (device_control_fields::DESTROY_CTX_0, &[ctx]),
                (device_control_fields::DESTROY_CTX_1, &[1]),
                (
                    device_control_fields::DESTROY_GPU_CONTEXT,
                    &CONTEXT.to_le_bytes(),
                ),
            ],
        );
        doorbell(&mut t.gpu.lock(), DOORBELL_DEVCTRL);
        wptr
    };
    let taken = || {
        kread32(
            &t.scene.memory,
            ring_state(DEVICE_CONTROL) + state::READ_PTR,
        )
    };
    let flush = destroy(0xff);
    assert_eq!(taken(), flush);
    let wptr = destroy(0);
    std::thread::sleep(A_WHILE);
    assert_eq!(taken(), flush, "the context goes under its job");
    t.end_job();
    eventually("the message is taken after the job", || taken() == wptr);
    assert_eq!(t.vertex_stamp(), fuzzing::VTX_VALUE);
}

/// A halt that the driver asks for during a job comes after the job, as when
/// the vCPU ran it, and a kick before that wakes the firmware from it.
#[test]
fn a_halt_on_request_waits_for_the_job() {
    let halted = |t: &Beside| {
        (
            t.scene.kread64(fuzzing::FW_STATUS + fw_status::HALT_COUNT),
            t.scene.kread32(fuzzing::FW_STATUS + fw_status::HALTED),
        )
    };
    let halt = MSG_HALT << MSG_SHIFT;
    let t = beside(nothing());
    t.vertex_flies();
    send(&mut t.gpu.lock(), EP_DOORBELL, halt);
    assert_eq!(halted(&t), (0, 0));
    t.end_job();
    eventually("the firmware halts after the job", || halted(&t) == (1, 1));
    assert_eq!(t.vertex_stamp(), fuzzing::VTX_VALUE);

    let t = beside(nothing());
    t.vertex_flies();
    send(&mut t.gpu.lock(), EP_DOORBELL, halt);
    t.kick(pipe::FRAGMENT, 2);
    assert_eq!(halted(&t), (1, 0));
    t.end_job();
    assert_eq!(t.next_job().pipe, pipe::FRAGMENT);
    t.end_job();
    eventually("both jobs end", || idle(&t.gpu));
}

/// A pause waits for the job that runs, whose end is there when it returns.
/// The next job starts when the machine runs again, whatever polls the GPU.
#[test]
fn a_pause_waits_for_the_job_and_the_next_starts_after_it() {
    let t = beside(nothing());
    t.vertex_flies();
    t.kick(pipe::FRAGMENT, 2);
    t.waits_for_the_job(
        |asc| asc.hold(true),
        |t| assert_eq!(t.vertex_stamp(), fuzzing::VTX_VALUE),
    );
    t.gpu.lock().poll_firmware();
    doorbell(&mut t.gpu.lock(), DOORBELL_KICKFW);
    std::thread::sleep(A_WHILE);
    assert!(t.no_job(), "a job starts in the pause");
    t.gpu.lock().hold(false);
    assert_eq!(t.next_job().pipe, pipe::FRAGMENT);
    t.end_job();
    eventually("the second job ends", || idle(&t.gpu));
}

/// A snapshot waits for the job that runs: what it saves has the end of the
/// job, and a queue whose job did not start runs after the restore.
#[test]
fn a_snapshot_waits_for_the_job_and_keeps_the_queue_behind_it() {
    let t = beside(nothing());
    t.vertex_flies();
    t.kick(pipe::FRAGMENT, 2);
    let mut saved = None;
    t.waits_for_the_job(
        |asc| {
            asc.quiesce();
            assert!(!asc.agx_function().unwrap().flying());
            saved = Some(asc.save_state().unwrap());
            // Of the two the test restores the saved one alone.
            asc.hold(true);
        },
        |t| assert_eq!(t.vertex_stamp(), fuzzing::VTX_VALUE),
    );
    let seen = Seen::default();
    let firmware = Firmware::new("apple/agx-test", t.scene.memory.clone(), REGIONS)
        .with_renderer(Box::new(seen.clone()));
    let mut other = gpu_of(&t.scene.memory, firmware);
    other.restore_state(&saved.unwrap()).unwrap();
    other.poll_firmware();
    let pipes: Vec<u32> = seen.0.lock().unwrap().iter().map(|j| j.pipe).collect();
    assert_eq!(pipes, [pipe::FRAGMENT]);
}

/// A stop of the GPU's CPU, its power domain, a reset of the machine, the
/// firmware's sleep and a new init message wait for the job: after each of
/// them the job writes no guest memory.
#[test]
fn nothing_writes_guest_memory_after_the_firmware_stops_or_starts_again() {
    type Stop = fn(&mut Asc);
    let stops: [(Stop, bool); 5] = [
        (|asc| asc.write(asc::CPU_CTRL, &0u32.to_le_bytes()), false),
        (|asc| asc.power(false), false),
        (|asc| asc.reset().unwrap(), false),
        (
            |asc| {
                let sleep = with_kind(MGMT_SET_IOP_PWR_STATE, u64::from(PWR_SLEEP));
                send(asc, EP_MGMT, sleep);
            },
            true,
        ),
        (
            |asc| {
                let init = INIT & ((1 << INIT_DATA_BITS) - 1);
                send(asc, EP_FIRMWARE, (MSG_INIT << MSG_SHIFT) | init);
            },
            true,
        ),
    ];
    for (stop, runs) in stops {
        let t = beside(Box::new(|job, users| {
            std::thread::sleep(A_WHILE);
            users
                .write(job.vm_slot, fuzzing::ATTACHMENT, &[0x77; 64])
                .unwrap();
        }));
        t.vertex_flies();
        t.waits_for_the_job(stop, |t| {
            let mut now = [0u8; 64];
            let at = fuzzing::user_phys(fuzzing::ATTACHMENT);
            t.scene
                .memory
                .read_slice(&mut now, GuestAddress(at))
                .unwrap();
            assert_eq!(now, [0x77; 64], "the job still runs");
        });
        assert_eq!(t.gpu.lock().running(), runs);
    }
}

/// The end of the VM waits for the job, so no thread uses guest memory or the
/// host GPU after it.
#[test]
fn the_end_of_the_vm_waits_for_the_job() {
    let over = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let t = beside({
        let over = over.clone();
        Box::new(move |_, _| {
            std::thread::sleep(A_WHILE);
            over.store(true, Ordering::SeqCst);
        })
    });
    t.vertex_flies();
    t.end_job();
    drop(t.gpu);
    assert!(over.load(Ordering::SeqCst));
}

/// The answer to a job that fails is the same on the thread as in place: the
/// events, the halt, the pending stamps, the fault information and what the
/// driver's recovery does.
#[test]
fn a_wrong_or_refused_job_has_the_same_answer_on_the_thread() {
    struct Fails(RenderError);
    impl Renderer for Fails {
        fn run(&mut self, job: &Job, _: &mut UserVm) -> Result<(), RenderError> {
            match job.pipe {
                pipe::VERTEX => Err(self.0.clone()),
                _ => Ok(()),
            }
        }
    }
    let errors = [
        RenderError::Refused("made up".into()),
        RenderError::Late("made up".into()),
        RenderError::Lost("made up".into()),
        RenderError::Fault {
            va: UNMAPPED,
            write: true,
            fault: Fault::NotMapped(1),
        },
    ];
    for error in errors {
        let run = |beside: bool| {
            let (gpu, scene) = gpu_on(Box::new(Fails(error.clone())), beside);
            let words = |n: u64| {
                let at = fuzzing::ring_messages(fuzzing::EVENT) + n * initdata::event::SIZE;
                [0, 1, 2, 3, 4].map(|w| scene.kread32(at + 4 * w))
            };
            let state = |gpu: &Gpu| {
                let mut asc = gpu.lock();
                (
                    [words(0), words(1), words(2)],
                    fault_register(&mut asc),
                    pending(&scene, 0),
                    scene.kread64(fuzzing::FW_STATUS + fw_status::HALT_COUNT),
                    scene.kread32(fuzzing::FW_STATUS + fw_status::HALTED),
                    stamp(&scene, fuzzing::STAMPS, fuzzing::VTX_SLOT),
                    scene.kread32(fuzzing::VTX_RING_STATE + queue_info::GPU_DONEPTR),
                    asc.agx_function().unwrap().state().queues.clone(),
                )
            };
            let which = scene.kick(pipe::VERTEX, fuzzing::VTX_INFO, 2, fuzzing::VTX_SLOT);
            doorbell(&mut gpu.lock(), which);
            eventually("the job fails", || {
                let event = scene.kread32(fuzzing::ring_state(fuzzing::EVENT) + 0x20);
                event == 1
            });
            let failed = state(&gpu);
            if matches!(error, RenderError::Refused(_)) {
                put_device_control_with(
                    &scene.memory,
                    device_control::RECOVER_CHANNEL,
                    &[
                        (
                            device_control_fields::RECOVER_PIPE,
                            &pipe::VERTEX.to_le_bytes(),
                        ),
                        (
                            device_control_fields::RECOVER_QUEUE,
                            &fuzzing::VTX_INFO.to_le_bytes(),
                        ),
                        (
                            device_control_fields::RECOVER_VALUE,
                            &fuzzing::VTX_VALUE.to_le_bytes(),
                        ),
                    ],
                );
                doorbell(&mut gpu.lock(), DOORBELL_DEVCTRL);
            } else {
                driver_recovers(&scene);
                gpu.lock().poll_firmware();
            }
            eventually("the driver recovers", || idle(&gpu));
            (failed, state(&gpu))
        };
        let in_place = run(false);
        assert_eq!(in_place.1.5, fuzzing::VTX_VALUE);
        assert_eq!(run(true), in_place, "{error}");
    }
}

/// What a renderer keeps between its jobs.
#[derive(Clone, Default)]
struct Keeps {
    resets: Arc<Mutex<u32>>,
    streams: Arc<Mutex<Vec<Stream>>>,
}

impl Renderer for Keeps {
    fn run(&mut self, _: &Job, _: &mut UserVm) -> Result<(), RenderError> {
        Ok(())
    }

    fn reset(&mut self) {
        *self.resets.lock().unwrap() += 1;
        self.streams.lock().unwrap().clear();
    }

    fn streams(&self) -> Vec<Stream> {
        self.streams.lock().unwrap().clone()
    }

    fn set_streams(&mut self, streams: Vec<Stream>) {
        *self.streams.lock().unwrap() = streams;
    }
}

/// A reset of the machine and a restored snapshot drop what the renderer
/// keeps of guest memory, which has other bytes after both. The streams that
/// vertex jobs left for their fragment jobs come back with the snapshot, whose
/// pause can fall between the two.
#[test]
fn a_reset_and_a_restore_drop_the_caches_and_a_restore_brings_the_streams() {
    let keeps = Keeps::default();
    let (gpu, _scene) = gpu_on(Box::new(keeps.clone()), true);
    let streams = vec![
        Stream {
            vm_slot: 1,
            address: 0x40,
            layers: 1,
        },
        Stream {
            vm_slot: 1,
            address: 0x80,
            layers: 2,
        },
    ];
    *keeps.streams.lock().unwrap() = streams.clone();
    let saved = gpu.lock().save_state().unwrap();
    let before = *keeps.resets.lock().unwrap();
    gpu.lock().reset().unwrap();
    assert_eq!(*keeps.resets.lock().unwrap(), before + 1);
    assert!(keeps.streams.lock().unwrap().is_empty());
    gpu.lock().restore_state(&saved).unwrap();
    assert_eq!(*keeps.resets.lock().unwrap(), before + 2);
    assert_eq!(*keeps.streams.lock().unwrap(), streams);
}

/// The renderer of the machine gives its streams and takes them, those of a
/// context in their order.
#[test]
fn the_vulkan_renderer_keeps_its_streams_over_a_snapshot() {
    use crate::apple::agx::vulkan::{Node, VulkanRenderer};
    let scene = Scene::new();
    let streams: Vec<Stream> = [(1, 0x90, 1), (1, 0x10, 3), (2, 0x50, 1)]
        .map(|(vm_slot, address, layers)| Stream {
            vm_slot,
            address,
            layers,
        })
        .to_vec();
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), Node::Software);
    renderer.set_streams(streams.clone());
    assert_eq!(renderer.streams(), streams);
    renderer.reset();
    assert!(renderer.streams().is_empty());
}
