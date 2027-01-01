//! Card #3182: the renderer on a thread of its own, beside the vCPUs. Each
//! rule of the module comment of `agx.rs`, with a renderer that says when a
//! job starts and waits for the test before it ends.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use super::*;
use crate::apple::agx::queue::{Stop, Stream, queue_info};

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
pub(super) fn gpu_on(renderer: Box<dyn Renderer>, beside: bool) -> (Gpu, Scene) {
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

pub(super) fn eventually(what: &str, mut is: impl FnMut() -> bool) {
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

/// Card #3573: the display hears of each job that the renderer ended, a refused
/// one too, on the render thread and inside a call, and of none that runs.
#[test]
fn a_job_counts_for_the_display_when_it_ends() {
    let t = beside(nothing());
    let count = t.gpu.lock().agx_function().unwrap().job_count();
    t.vertex_flies();
    assert_eq!(count.load(Ordering::SeqCst), 0, "it runs");
    let refused = RenderError::Refused("a test".into());
    t.release.send(Err(refused)).unwrap();
    eventually("the job is counted", || count.load(Ordering::SeqCst) == 1);

    let (gpu, scene) = gpu_on(Box::new(NullRenderer::default()), false);
    let count = gpu.lock().agx_function().unwrap().job_count();
    let which = scene.kick(pipe::VERTEX, fuzzing::VTX_INFO, 2, fuzzing::VTX_SLOT);
    doorbell(&mut gpu.lock(), which);
    assert_eq!(count.load(Ordering::SeqCst), 1);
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
/// page that it had, and the next job takes the new page, with a flush request
/// and without one. The request is answered while the job runs: the driver of
/// macOS panics when the answer takes as long as a long job.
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
        for slot in [fuzzing::VM_SLOT, 64] {
            assert_eq!(t.scene.flush_state(slot), uat::handoff::FLUSH_DONE);
        }
    }
    moved.send(()).unwrap();
    t.kick(pipe::FRAGMENT, 2);
    t.next_job();
    t.end_job();
    eventually("both jobs end", || idle(&t.gpu));
    assert_eq!(*seen.lock().unwrap(), [(old, old), (new, new)]);
}

/// `DestroyContext` of the job's context comes after the job, inside the write,
/// where the driver finds it done. A cache flush and a `DestroyContext` of
/// another context do not wait.
#[test]
fn destroy_context_waits_for_the_job_inside_the_write() {
    const CONTEXT: u64 = KVA + 0xe_0000;
    let destroy = |t: &Beside, ctx: u8, context: u64| {
        put_device_control_with(
            &t.scene.memory,
            device_control::DESTROY_CONTEXT,
            &[
                (device_control_fields::DESTROY_CTX_0, &[ctx]),
                (device_control_fields::DESTROY_CTX_1, &[1]),
                (
                    device_control_fields::DESTROY_GPU_CONTEXT,
                    &context.to_le_bytes(),
                ),
            ],
        )
    };
    let taken = |t: &Beside| {
        kread32(
            &t.scene.memory,
            ring_state(DEVICE_CONTROL) + state::READ_PTR,
        )
    };
    let flies = || {
        let t = beside(nothing());
        t.scene
            .kwrite64(fuzzing::VTX_INFO + queue_info::GPU_CONTEXT, CONTEXT);
        t.vertex_flies();
        t
    };
    let t = flies();
    for (ctx, context) in [(0xff, CONTEXT), (0, CONTEXT + 0x4000)] {
        let wptr = destroy(&t, ctx, context);
        doorbell(&mut t.gpu.lock(), DOORBELL_DEVCTRL);
        assert_eq!(taken(&t), wptr);
        assert_eq!(t.vertex_stamp(), NOT_YET);
    }
    let wptr = destroy(&t, 0, CONTEXT);
    t.waits_for_the_job(
        |asc| doorbell(asc, DOORBELL_DEVCTRL),
        |t| {
            assert_eq!(taken(t), wptr);
            assert_eq!(t.vertex_stamp(), fuzzing::VTX_VALUE);
        },
    );
}

/// A job of a test that nobody stops ends after this time, so that the test
/// fails and does not hang.
pub(super) const NOBODY_STOPS: Duration = Duration::from_secs(20);

/// A renderer whose first job runs until it is stopped, and then ends with the
/// error that `ends` makes.
#[derive(Clone)]
struct Endless {
    ran: Arc<Mutex<Vec<u32>>>,
    stop: Arc<Mutex<Stop>>,
    ends: fn(String) -> RenderError,
}

impl Renderer for Endless {
    fn run(&mut self, job: &Job, _: &mut UserVm) -> Result<(), RenderError> {
        let first = {
            let mut ran = self.ran.lock().unwrap();
            ran.push(job.pipe);
            ran.len() == 1
        };
        let stop = self.stop.lock().unwrap().clone();
        let start = Instant::now();
        while first && !stop.load(Ordering::SeqCst) && start.elapsed() < NOBODY_STOPS {
            std::thread::sleep(Duration::from_micros(100));
        }
        match first && stop.load(Ordering::SeqCst) {
            true => Err((self.ends)("the test's".into())),
            false => Ok(()),
        }
    }
    fn stop_by(&mut self, stop: Stop) {
        *self.stop.lock().unwrap() = stop;
    }
}

/// The first job is on `pipe` and never ends, a fragment job waits behind it,
/// and the driver of 13.5 asked for a halt 5 s after the start. `at` moves the
/// clock on.
struct Slow {
    gpu: Gpu,
    scene: Scene,
    renderer: Endless,
    now: Arc<std::sync::atomic::AtomicU64>,
    pipe: u32,
}

const SECOND: u64 = 1_000_000_000;

impl Slow {
    fn new(pipe: u32, ends: fn(String) -> RenderError) -> Self {
        let renderer = Endless {
            ran: Arc::default(),
            stop: Arc::default(),
            ends,
        };
        let (gpu, scene) = gpu_on(Box::new(renderer.clone()), true);
        let now = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let clock = now.clone();
        let firmware = Arc::new(move || clock.load(Ordering::SeqCst));
        gpu.lock().agx_function().unwrap().set_call_clock(firmware);
        let mut wptr = 2;
        if pipe == pipe::COMPUTE {
            scene.compute_for_vertex();
            wptr = 1;
        }
        let which = scene.kick(pipe, fuzzing::VTX_INFO, wptr, fuzzing::VTX_SLOT);
        doorbell(&mut gpu.lock(), which);
        // The fragment job waits for no stamp of the first job.
        use crate::apple::agx::queue::layout::barrier::{WAIT_STAMP, WAIT_VALUE};
        let free = fuzzing::STAMPS + 4 * u64::from(fuzzing::FRAG_SLOT);
        scene.kwrite64(fuzzing::BARRIER + WAIT_STAMP, free);
        scene.kwrite32(fuzzing::BARRIER + WAIT_VALUE, scene.kread32(free));
        let which = scene.kick(pipe::FRAGMENT, fuzzing::FRAG_INFO, 2, fuzzing::FRAG_SLOT);
        doorbell(&mut gpu.lock(), which);
        eventually("the job runs", || renderer.ran.lock().unwrap().len() == 1);
        let slow = Self {
            gpu,
            scene,
            renderer,
            now,
            pipe,
        };
        slow.at(5 * SECOND);
        // The answer of a request before this one, which had the same number.
        let count = fuzzing::FW_STATUS + fw_status::HALT_COUNT;
        slow.scene.kwrite64(count, 1);
        send(&mut slow.gpu.lock(), EP_DOORBELL, MSG_HALT << MSG_SHIFT);
        slow
    }

    fn at(&self, now: u64) {
        self.now.store(now, Ordering::SeqCst);
        self.gpu.lock().poll_firmware();
    }

    fn ran(&self) -> Vec<u32> {
        self.renderer.ran.lock().unwrap().clone()
    }

    /// The count of the halts, and the word of a halt.
    fn halts(&self) -> (u64, u32) {
        (
            self.scene
                .kread64(fuzzing::FW_STATUS + fw_status::HALT_COUNT),
            self.scene.kread32(fuzzing::FW_STATUS + fw_status::HALTED),
        )
    }

    fn stamp(&self) -> u32 {
        stamp(&self.scene, fuzzing::STAMPS, fuzzing::VTX_SLOT)
    }

    /// The request has its answer, the first event is the error of the job, and
    /// `RecoverChannel` takes it off its queue.
    fn recovers(&self) {
        eventually("the request has its answer", || self.halts() == (1, 0));
        let at = fuzzing::ring_messages(fuzzing::EVENT);
        let words = [0, 1, 2, 3, 4].map(|n| self.scene.kread32(at + 4 * n));
        let (slot, value) = (fuzzing::VTX_SLOT, fuzzing::VTX_VALUE);
        let error = [event_msg::CHANNEL_ERROR, event_msg::ABORTED];
        assert_eq!(words, [error[0], error[1], self.pipe, slot, value]);
        assert_eq!(pending(&self.scene, 0), (0, 0));
        assert_eq!(self.stamp(), NOT_YET);
        eventually("the other queues run on", || self.ran().len() == 2);
        let queue = fuzzing::VTX_INFO.to_le_bytes();
        put_device_control_with(
            &self.scene.memory,
            device_control::RECOVER_CHANNEL,
            &[
                (
                    device_control_fields::RECOVER_PIPE,
                    &self.pipe.to_le_bytes(),
                ),
                (device_control_fields::RECOVER_QUEUE, &queue),
                (device_control_fields::RECOVER_VALUE, &value.to_le_bytes()),
            ],
        );
        doorbell(&mut self.gpu.lock(), DOORBELL_DEVCTRL);
        eventually("every queue is empty", || idle(&self.gpu));
        assert_eq!(self.ran(), [self.pipe, pipe::FRAGMENT]);
        assert_eq!(self.stamp(), value);
        let fragment = stamp(&self.scene, fuzzing::STAMPS, fuzzing::FRAG_SLOT);
        assert_eq!(fragment, fuzzing::FRAG_VALUE);
        assert_eq!(self.halts(), (1, 0));
    }
}

/// Card #3220, stop G1301: the driver asks for a halt while a compute job runs
/// too long. The job ends at once, before its next submission, with a
/// `ChannelError`. The driver's `RecoverChannel` retires it.
#[test]
fn a_halt_stops_the_compute_job_that_runs_and_recover_channel_retires_it() {
    Slow::new(pipe::COMPUTE, RenderError::Stopped).recovers();
}

/// Stop G3520 (card #3863): the log says what each halt request met, if the job
/// was told to stop, when the request had its answer, and how long a compute job
/// ran.
#[test]
fn the_log_has_each_halt_request_and_its_answer() {
    let slow = Slow::new(pipe::COMPUTE, RenderError::Stopped);
    slow.recovers();
    let lines = |slow: &Slow| {
        let mut gpu = slow.gpu.lock();
        let mut lines = gpu.agx_function().unwrap().halt_lines.clone();
        // The stop can end the job inside the call of the request.
        lines.sort();
        lines
    };
    let asked = "G3520: the driver asks for a halt:";
    assert_eq!(
        lines(&slow),
        [
            "G3520: a compute job ends after 5.000 s, told to stop".into(),
            format!(
                "{asked} a compute job of 5.000 s in the air, 0 that wait for a pipeline: told to stop"
            ),
            "G3520: the halt request is answered 0.000 s after it came, 0 queue(s) waited for it"
                .into(),
        ]
    );
    let slow = Slow::new(pipe::VERTEX, RenderError::Stopped);
    slow.at(5 * SECOND + HALT_RENDER_NS);
    slow.recovers();
    assert_eq!(
        lines(&slow),
        [
            format!(
                "{asked} a vertex job of 5.000 s in the air, 0 that wait for a pipeline: not told to stop yet, because it is a render"
            ),
            "G3520: the halt request is answered 4.000 s after it came, 1 queue(s) waited for it"
                .into(),
            "G3520: the job is told to stop 4.000 s after the request".into(),
        ]
    );
}

/// Stop G1410 (card #3673): a render gets [`HALT_RENDER_NS`] after the request,
/// and the vCPU does not wait for it. Then it is stopped as a compute job is.
/// macOS 13.5 panicked when the answer came with the end of a render of 12 s.
#[test]
fn a_halt_stops_a_render_that_goes_on_and_recover_channel_retires_it() {
    let slow = Slow::new(pipe::VERTEX, RenderError::Stopped);
    slow.at(5 * SECOND + HALT_RENDER_NS - 1);
    std::thread::sleep(A_WHILE);
    // The request has no answer yet, although the one before it had.
    assert_eq!((slow.halts(), slow.ran().len()), ((0, 0), 1));
    slow.at(5 * SECOND + HALT_RENDER_NS);
    slow.recovers();
}

/// Card #3747: a render waited for a pipeline when the driver asked for a halt,
/// and starts again after it. The limit of a render counts from the request.
/// With a start near that limit or past it the render has [`HALT_RESTART_NS`].
/// Another job that started after the request goes on.
#[test]
fn a_halt_stops_a_render_that_starts_again_after_the_request() {
    use super::queue::{Built, layout::barrier};
    const ASKED: u64 = 5 * SECOND;
    let limit = ASKED + HALT_RENDER_NS;
    for (again, stops) in [
        (ASKED + SECOND, limit),
        (limit - 1, limit - 1 + HALT_RESTART_NS),
        (limit + SECOND / 2, limit + SECOND / 2 + HALT_RESTART_NS),
    ] {
        let t = beside(nothing());
        let now = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let clock = now.clone();
        let clock = Arc::new(move || clock.load(Ordering::SeqCst));
        t.gpu.lock().agx_function().unwrap().set_call_clock(clock);
        let at = |ns: u64| {
            now.store(ns, Ordering::SeqCst);
            t.gpu.lock().poll_firmware();
        };
        let flying = || t.gpu.lock().agx_function().unwrap().flying();
        let stopped = || {
            let mut gpu = t.gpu.lock();
            gpu.agx_function().unwrap().stop.load(Ordering::SeqCst)
        };
        t.vertex_flies();
        let built = Built::default();
        let waits = Err(RenderError::Builds(built.clone()));
        t.release.send(waits).unwrap();
        eventually("the render is back in its queue", || !flying());
        at(ASKED);
        send(&mut t.gpu.lock(), EP_DOORBELL, MSG_HALT << MSG_SHIFT);

        // The fragment job waits for no stamp of the first job.
        let free = fuzzing::STAMPS + 4 * u64::from(fuzzing::FRAG_SLOT);
        t.scene
            .kwrite64(fuzzing::BARRIER + barrier::WAIT_STAMP, free);
        t.scene.kwrite32(
            fuzzing::BARRIER + barrier::WAIT_VALUE,
            t.scene.kread32(free),
        );
        t.kick(pipe::FRAGMENT, 2);
        assert_eq!(t.next_job().pipe, pipe::FRAGMENT);
        at(again);
        assert!(!stopped(), "a job that started after the request");
        t.end_job();
        eventually("the fragment job ends", || !flying());

        built.over();
        at(again);
        assert_eq!(t.next_job().pipe, pipe::VERTEX);
        at(stops - 1);
        assert!(!stopped(), "before the limit, start at {again}");
        at(stops);
        assert!(stopped(), "at the limit, start at {again}");
        let stop = Err(RenderError::Stopped("the test's".into()));
        t.release.send(stop).unwrap();
        let count = fuzzing::FW_STATUS + fw_status::HALT_COUNT;
        eventually("the request has its answer", || t.scene.kread64(count) == 1);
        let mut gpu = t.gpu.lock();
        let queues = &gpu.agx_function().unwrap().state().queues;
        assert_eq!(queues.errored.len(), 1);
    }
}

/// Card #3747: two renders wait for a pipeline at the request, and both start
/// again at [`HALT_BUILDS_NS`]. The end of the first one does not answer the
/// request while the other one is not over. That one would wait on, and the
/// driver would hear nothing of it. A second request before the answer does not
/// put the limit off.
#[test]
fn a_halt_request_is_answered_when_every_job_that_it_met_is_over() {
    use super::queue::{Built, layout::barrier};
    const ASKED: u64 = 5 * SECOND;
    let t = beside(nothing());
    let now = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let clock = now.clone();
    let clock = Arc::new(move || clock.load(Ordering::SeqCst));
    t.gpu.lock().agx_function().unwrap().set_call_clock(clock);
    let flying = || t.gpu.lock().agx_function().unwrap().flying();
    let halt = || send(&mut t.gpu.lock(), EP_DOORBELL, MSG_HALT << MSG_SHIFT);
    let count = || t.scene.kread64(fuzzing::FW_STATUS + fw_status::HALT_COUNT);
    let waits = || Err(RenderError::Builds(Built::default()));
    // The fragment job waits for no stamp of the vertex job.
    let free = fuzzing::STAMPS + 4 * u64::from(fuzzing::FRAG_SLOT);
    t.scene
        .kwrite64(fuzzing::BARRIER + barrier::WAIT_STAMP, free);
    t.scene.kwrite32(
        fuzzing::BARRIER + barrier::WAIT_VALUE,
        t.scene.kread32(free),
    );
    t.vertex_flies();
    t.release.send(waits()).unwrap();
    eventually("the vertex job is back", || !flying());
    t.kick(pipe::FRAGMENT, 2);
    assert_eq!(t.next_job().pipe, pipe::FRAGMENT);
    t.release.send(waits()).unwrap();
    eventually("the fragment job is back", || !flying());

    now.store(ASKED, Ordering::SeqCst);
    halt();
    now.store(ASKED + HALT_BUILDS_NS - 1, Ordering::SeqCst);
    halt();
    assert!(t.no_job(), "before the limit");
    now.store(ASKED + HALT_BUILDS_NS, Ordering::SeqCst);
    t.gpu.lock().poll_firmware();
    let first = t.next_job().pipe;
    t.end_job();
    let second = t.next_job().pipe;
    assert_ne!(first, second);
    assert_eq!(count(), 0, "the other job is not over");
    t.release.send(waits()).unwrap();
    eventually("the request has its answer", || count() == 1);
    let mut gpu = t.gpu.lock();
    let queues = &gpu.agx_function().unwrap().state().queues;
    assert_eq!(queues.errored.len(), 1);
    assert_eq!(queues.errored[0].pipe, second);
    assert!(!queues.builds());
}

/// Card #3673: after the driver's request a job past its deadline, and one whose
/// device the host lost, end as a stopped one. The driver of 13.5 panics at the
/// `Timeout` event (run c3220a3, TR).
#[test]
fn a_job_that_is_late_after_the_drivers_request_gives_no_timeout() {
    for ends in [RenderError::Late, RenderError::Lost] {
        let slow = Slow::new(pipe::VERTEX, ends);
        slow.at(5 * SECOND + HALT_RENDER_NS);
        slow.recovers();
    }
}

/// A call that waits for all ready jobs starts the next one itself, while it
/// holds the lock that the thread's waker needs. In a boot of macOS 13.5 the
/// two waited for each other for ever (stop G1164, card #3182).
#[test]
fn a_call_that_waits_for_two_jobs_ends_both() {
    const CONTEXT: u64 = KVA + 0xe_0000;
    let t = beside(nothing());
    for info in [fuzzing::VTX_INFO, fuzzing::FRAG_INFO] {
        t.scene.kwrite64(info + queue_info::GPU_CONTEXT, CONTEXT);
    }
    t.vertex_flies();
    t.kick(pipe::FRAGMENT, 2);
    put_device_control_with(
        &t.scene.memory,
        device_control::DESTROY_CONTEXT,
        &[(
            device_control_fields::DESTROY_GPU_CONTEXT,
            &CONTEXT.to_le_bytes(),
        )],
    );
    let (done, over) = channel();
    let gpu = t.gpu.clone();
    // Not a scoped thread: in a failure it never ends.
    std::thread::spawn(move || {
        doorbell(&mut gpu.lock(), DOORBELL_DEVCTRL);
        let _ = done.send(());
    });
    eventually("the call has the lock", || t.gpu.is_locked());
    t.end_job();
    let entered = t.entered.lock().unwrap();
    let second = entered.recv_timeout(Duration::from_secs(5));
    assert_eq!(second.expect("the second job starts").pipe, pipe::FRAGMENT);
    t.end_job();
    over.recv_timeout(Duration::from_secs(5))
        .expect("the call ends after both jobs");
}

/// The same at the thread alone: with a waker that never gets the lock, each
/// job that is sent still runs, and the thread ends when it is dropped.
#[test]
fn a_waker_that_never_gets_the_lock_holds_up_no_job() {
    use crate::apple::agx::thread::{Hardware, RenderThread};
    let (entered, _jobs) = channel();
    let (release, released) = channel();
    let mut hardware = Hardware {
        renderer: Box::new(Stepped {
            entered,
            release: released,
            end: nothing(),
        }),
        users: UserVm::new(Scene::new().memory.clone(), fuzzing::TTBS),
        lost: false,
    };
    let job = Job {
        pipe: pipe::VERTEX,
        command: 0,
        vm_slot: 0,
        stream: 0,
        usc_base: 0,
        attachments: Vec::new(),
        fragment: None,
        sampler_heap: 0,
        sampler_count: 0,
        layers: 1,
    };
    let thread = RenderThread::start(|| false).unwrap();
    for _ in 0..3 {
        release.send(Ok(())).unwrap();
        thread.fly(job.clone(), hardware);
        let landed = thread.wait();
        assert!(landed.result.is_ok());
        hardware = landed.hardware;
    }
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
    // With the stream of the vertex job that ended before the save.
    let jobs = seen.0.lock().unwrap();
    let jobs: Vec<(u32, u64)> = jobs.iter().map(|j| (j.pipe, j.stream)).collect();
    assert_eq!(jobs, [(pipe::FRAGMENT, fuzzing::VDM_STREAM)]);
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

/// A reset of the machine and a restored snapshot drop what the renderer
/// keeps of guest memory, which has other bytes after both.
#[test]
fn a_reset_and_a_restore_drop_the_caches_of_the_renderer() {
    #[derive(Clone, Default)]
    struct Resets(Arc<Mutex<u32>>);
    impl Renderer for Resets {
        fn run(&mut self, _: &Job, _: &mut UserVm) -> Result<(), RenderError> {
            Ok(())
        }
        fn reset(&mut self) {
            *self.0.lock().unwrap() += 1;
        }
    }
    let resets = Resets::default();
    let (gpu, _scene) = gpu_on(Box::new(resets.clone()), true);
    let saved = gpu.lock().save_state().unwrap();
    let before = *resets.0.lock().unwrap();
    gpu.lock().reset().unwrap();
    assert_eq!(*resets.0.lock().unwrap(), before + 1);
    gpu.lock().restore_state(&saved).unwrap();
    assert_eq!(*resets.0.lock().unwrap(), before + 2);
}

/// Card #3695 (G2370): the guest switches the power of the GPU off with a
/// write of a vCPU, and the renderer needs long to free what it keeps. The
/// vCPU goes on at once, and the renderer is empty before the next job.
#[test]
fn the_power_goes_off_without_a_wait_for_the_renderer_to_forget() {
    struct Forgets(Sender<&'static str>, Receiver<()>);
    impl Renderer for Forgets {
        fn run(&mut self, _: &Job, _: &mut UserVm) -> Result<(), RenderError> {
            self.0.send("job").unwrap();
            Ok(())
        }
        fn reset(&mut self) {
            // As long as the test wants. On the thread of the vCPU nobody
            // would say when, so the wait has an end.
            let _ = self.1.recv_timeout(Duration::from_secs(2));
            self.0.send("empty").unwrap();
        }
    }
    let (say, said) = channel();
    let (go, wait) = channel();
    let (gpu, scene) = gpu_on(Box::new(Forgets(say, wait)), true);
    let kept = gpu.lock().agx_function().unwrap().state().clone();
    gpu.lock().agx_function().unwrap().power_off();
    assert!(said.try_recv().is_err(), "the vCPU emptied the renderer");
    {
        let mut asc = gpu.lock();
        let firmware = asc.agx_function().unwrap();
        firmware.power_on();
        firmware.resume(kept);
        let kick = scene.kick(pipe::VERTEX, fuzzing::VTX_INFO, 2, fuzzing::VTX_SLOT);
        doorbell(&mut asc, kick);
    }
    go.send(()).unwrap();
    let next = || said.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!([next(), next()], ["empty", "job"]);
}

/// While a job runs the guest queues more renders, and those of two queues of
/// one context can come to their fragment jobs in another order than to their
/// vertex jobs. Each fragment job gets the stream of the vertex job whose
/// stamp its barrier waited for.
#[test]
fn a_fragment_job_takes_the_stream_of_the_vertex_job_that_its_barrier_names() {
    use super::queue::layout;
    let (mut gpu, scene, seen) = gpu_with_job();
    let stream = |n: u64| fuzzing::VDM_STREAM + 0x40 * n;
    let value = |n: u64| fuzzing::VTX_VALUE + 0x100 * n as u32;
    let mut kick = |pipe: u32, wptr: u32| {
        let (info, ring_state, slot) = match pipe {
            pipe::VERTEX => (
                fuzzing::VTX_INFO,
                fuzzing::VTX_RING_STATE,
                fuzzing::VTX_SLOT,
            ),
            _ => (
                fuzzing::FRAG_INFO,
                fuzzing::FRAG_RING_STATE,
                fuzzing::FRAG_SLOT,
            ),
        };
        scene.kwrite32(ring_state + queue_info::CPU_WPTR, wptr);
        let which = scene.kick(pipe, info, wptr, slot);
        doorbell(&mut gpu, which);
    };
    // More renders than the 16 that the model kept once.
    const RENDERS: u64 = 20;
    for n in 0..RENDERS {
        use layout::vertex::{JOB_PARAMS1, META, VDM_CTRL_STREAM_BASE};
        let base = fuzzing::RUN_VERTEX + JOB_PARAMS1 + VDM_CTRL_STREAM_BASE;
        scene.kwrite64(base, stream(n));
        let meta = fuzzing::RUN_VERTEX + META + layout::meta::STAMP_VALUE;
        scene.kwrite32(meta, value(n));
        // The value of FinalizeVertex.
        scene.kwrite32(fuzzing::VTX_MICROSEQ + 0x18c + 4 + 0x44, value(n));
        scene.kwrite64(fuzzing::VTX_RING + 8 * (1 + n), fuzzing::RUN_VERTEX);
        kick(pipe::VERTEX, 2 + n as u32);
    }
    let order = || (0..RENDERS).map(|n| n * 7 % RENDERS);
    for (at, n) in order().enumerate() {
        let wait = fuzzing::BARRIER + layout::barrier::WAIT_VALUE;
        scene.kwrite32(wait, value(n));
        let ring = fuzzing::FRAG_RING + 16 * at as u64;
        scene.kwrite64(ring, fuzzing::BARRIER);
        scene.kwrite64(ring + 8, fuzzing::RUN_FRAGMENT);
        kick(pipe::FRAGMENT, 2 + 2 * at as u32);
    }
    let jobs = seen.0.lock().unwrap();
    let of = |pipe| jobs.iter().filter(move |j| j.pipe == pipe);
    let vertex: Vec<u64> = of(pipe::VERTEX).map(|j| j.stream).collect();
    assert_eq!(vertex, (0..RENDERS).map(stream).collect::<Vec<_>>());
    let fragment: Vec<u64> = of(pipe::FRAGMENT).map(|j| j.stream).collect();
    assert_eq!(fragment, order().map(stream).collect::<Vec<_>>());
}

/// Without a barrier that names a vertex job, a fragment job takes the oldest
/// stream of its own context.
#[test]
fn a_fragment_job_without_such_a_barrier_takes_the_oldest_stream_of_its_context() {
    let stream = |vm_slot, address| Stream {
        vm_slot,
        address,
        layers: 1,
        stamps: vec![(KVA, address as u32)],
        context: None,
    };
    let mut state = queue::QueueState {
        streams: vec![stream(2, 1), stream(1, 2), stream(1, 3)],
        passed: vec![queue::Passed {
            queue: 9,
            stamp: KVA,
            value: 3,
            context: None,
        }],
        ..Default::default()
    };
    let mut take = |queue, vm_slot| state.stream_of(queue, vm_slot).map(|s| s.address);
    assert_eq!(take(8, 1), Some(2));
    assert_eq!(take(9, 1), Some(3));
    assert_eq!(take(9, 1), None);
    assert_eq!(take(9, 2), Some(1));
}

/// Card #3220: the debug switch holds the next job of the pipe that its order
/// names, for the time that it names, once. A job of another pipe leaves the
/// order, and past the deadline a held job is late.
#[test]
fn an_order_in_the_file_holds_one_job_of_its_pipe() {
    use crate::apple::agx::hold::Held;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("order");
    let seen = Seen::default();
    let mut held = Held::new(Box::new(seen.clone()), file.clone());
    held.deadline = Duration::from_millis(100);
    let mut users = UserVm::new(Scene::new().memory.clone(), fuzzing::TTBS);
    let mut run = |pipe: u32| {
        let job = Job {
            pipe,
            command: 0,
            vm_slot: 0,
            stream: 0,
            usc_base: 0,
            attachments: Vec::new(),
            fragment: None,
            sampler_heap: 0,
            sampler_count: 0,
            layers: 1,
        };
        let started = Instant::now();
        (held.run(&job, &mut users), started.elapsed())
    };
    std::fs::write(&file, "compute 60\n").unwrap();
    assert!(run(pipe::VERTEX).0.is_ok() && file.exists());
    let (result, took) = run(pipe::COMPUTE);
    assert!(result.is_ok() && took >= Duration::from_millis(60));
    assert!(!file.exists());
    for wrong in ["compute", "blitter 60", "compute -1"] {
        std::fs::write(&file, wrong).unwrap();
        assert!(run(pipe::COMPUTE).0.is_ok() && file.exists(), "{wrong}");
    }
    assert_eq!(seen.0.lock().unwrap().len(), 5);
    std::fs::write(&file, "compute 60000").unwrap();
    assert!(matches!(run(pipe::COMPUTE).0, Err(RenderError::Late(_))));
    assert_eq!(seen.0.lock().unwrap().len(), 5);
}

/// Stop G2350 (card #3578): the firmware goes on with its queues for a limited
/// time after the request to sleep. What is left then runs after the wake, and
/// not when the AP stops the CPU and the power domain. The sleep that ends its
/// queues in time leaves nothing.
#[test]
fn a_sleep_keeps_the_work_past_its_limit_for_the_wake() {
    for late in [true, false] {
        let ns = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let step = if late { SLEEP_DRAIN_NS } else { 0 };
        let next = Arc::new(Mutex::new(None::<Sender<Result<(), RenderError>>>));
        let t = beside({
            let (ns, next) = (ns.clone(), next.clone());
            // A job takes `step`, and the job behind it may end by itself.
            Box::new(move |_, _| {
                ns.fetch_add(step, Ordering::SeqCst);
                if let Some(release) = next.lock().unwrap().take() {
                    release.send(Ok(())).unwrap();
                }
            })
        });
        *next.lock().unwrap() = Some(t.release.clone());
        let clock = Arc::new(move || ns.load(Ordering::SeqCst));
        let mut gpu = t.gpu.lock();
        gpu.agx_function().unwrap().set_call_clock(clock);
        drop(gpu);
        t.vertex_flies();
        t.kick(pipe::FRAGMENT, 2);
        t.waits_for_the_job(
            |asc| {
                for kind in [MGMT_SET_AP_PWR_STATE, MGMT_SET_IOP_PWR_STATE] {
                    send(asc, EP_MGMT, with_kind(kind, u64::from(PWR_IDLE)));
                }
                poll(asc);
                asc.write(asc::CPU_CTRL, &0u32.to_le_bytes());
                asc.power(false);
            },
            |t| assert_eq!(t.vertex_stamp(), fuzzing::VTX_VALUE),
        );
        let fragment = || stamp(&t.scene, fuzzing::STAMPS, fuzzing::FRAG_SLOT);
        let ran = fragment() == fuzzing::FRAG_VALUE;
        assert_eq!(ran, !late, "the fragment job before the sleep");
        t.gpu.lock().power(true);
        super::sleep::warm_start(&mut t.gpu.lock());
        t.gpu.lock().poll_firmware();
        eventually("the queues are empty", || idle(&t.gpu));
        assert_eq!(fragment(), fuzzing::FRAG_VALUE);
    }
}

/// The AP wakes a firmware whose CPU it did not stop: the work that waited
/// starts.
#[test]
fn a_wake_with_no_stop_of_the_cpu_goes_on_with_the_queues() {
    let t = beside(nothing());
    let power = |state| {
        let message = with_kind(MGMT_SET_IOP_PWR_STATE, u64::from(state));
        send(&mut t.gpu.lock(), EP_MGMT, message);
    };
    power(PWR_IDLE);
    t.kick(pipe::VERTEX, 2);
    std::thread::sleep(A_WHILE);
    assert!(t.no_job(), "it sleeps");
    power(PWR_INIT);
    assert_eq!(t.next_job().pipe, pipe::VERTEX);
    t.end_job();
    eventually("the job ends", || idle(&t.gpu));
}

/// G2670 (card #3645): a render that waits for a pipeline of the host is at the
/// head of its queue again, with none of its stamps, and the jobs of the other
/// queues run. When the pipeline is there it starts again, with the vertex
/// stream that it had, and what a snapshot keeps in between has that stream.
#[test]
fn a_render_that_waits_for_a_pipeline_lets_the_other_queues_run() {
    use super::queue::{Built, layout};
    let t = beside(nothing());
    let frag_stamp = || stamp(&t.scene, fuzzing::STAMPS, fuzzing::FRAG_SLOT);
    let before = frag_stamp();
    t.vertex_flies();
    t.kick(pipe::FRAGMENT, 2);
    t.end_job();
    let render = t.next_job();
    assert_eq!(render.pipe, pipe::FRAGMENT);
    let built = Built::default();
    let waits = Err(RenderError::Builds(built.clone()));
    t.release.send(waits).unwrap();
    let flying = || t.gpu.lock().agx_function().unwrap().flying();
    eventually("the render is back in its queue", || !flying());

    // A vertex job with a stream of its own runs beside it.
    let base =
        fuzzing::RUN_VERTEX + layout::vertex::JOB_PARAMS1 + layout::vertex::VDM_CTRL_STREAM_BASE;
    t.scene.kwrite64(base, render.stream + 0x40);
    t.scene
        .kwrite64(fuzzing::VTX_RING + 16, fuzzing::RUN_VERTEX);
    t.scene
        .kwrite32(fuzzing::VTX_RING_STATE + queue_info::CPU_WPTR, 3);
    t.kick(pipe::VERTEX, 3);
    let other = t.next_job();
    assert_eq!(
        (other.pipe, other.stream),
        (pipe::VERTEX, render.stream + 0x40)
    );
    t.end_job();
    eventually("the vertex job ends", || !flying());
    t.gpu.lock().poll_firmware();
    std::thread::sleep(A_WHILE);
    assert!(t.no_job(), "the pipeline is not there");
    assert_eq!(frag_stamp(), before);
    {
        let mut gpu = t.gpu.lock();
        let queues = &gpu.agx_function().unwrap().state().queues;
        let kept = serde_json::to_string(queues).unwrap();
        let back: queue::QueueState = serde_json::from_str(&kept).unwrap();
        assert_eq!(back.put_back.len(), 1);
        assert_eq!(back.put_back[0].stream.address, render.stream);
        assert!(queues.builds() && !back.builds(), "it looks again");
    }

    built.over();
    t.gpu.lock().poll_firmware();
    let again = t.next_job();
    assert_eq!(again, render);
    t.end_job();
    eventually("the render ends", || idle(&t.gpu));
    assert_ne!(frag_stamp(), before);
}
