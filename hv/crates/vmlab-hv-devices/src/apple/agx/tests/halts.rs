//! Stop G3520 (card #3863): what the answer to the driver's request for a halt
//! waits for, when a render waits for a pipeline of the host and a compute job
//! builds one slow kernel after the other. The guest panicked about 7 s after a
//! request without an answer (mark TR).

use std::sync::atomic::{AtomicBool, AtomicU64};
use std::time::Duration;

use super::thread::eventually;
use super::*;
use crate::apple::agx::queue::{Built, Stop, layout::barrier};

const SECOND: u64 = 1_000_000_000;
/// The step of the clock.
const STEP: u64 = SECOND / 10;
/// The time that the host builds one kernel of the compute job.
const BUILD: u64 = SECOND;
const KERNELS: usize = 12;

/// The clock of the test, which goes on by a step when the job or the test says
/// so, and not before the firmware looked twice.
#[derive(Clone, Default)]
struct Time {
    now: Arc<AtomicU64>,
    looks: Arc<AtomicU64>,
    /// The test is over: nothing waits.
    over: Arc<AtomicBool>,
}

impl Time {
    fn now(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }

    fn step_of_a_job(&self) {
        let looks = self.looks.load(Ordering::SeqCst);
        self.now.fetch_add(STEP, Ordering::SeqCst);
        while self.looks.load(Ordering::SeqCst) < looks + 2 && !self.over.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_micros(50));
        }
    }
}

/// A job that started: its pipe, the time, and if the request had its answer.
/// The test itself sees an answer only at its next look, when a job that started
/// behind it can have moved the clock.
#[derive(Clone, Copy)]
struct Start {
    pipe: u32,
    at: u64,
    answered: bool,
}

fn has_answer(scene: &Scene) -> bool {
    scene.kread64(fuzzing::FW_STATUS + fw_status::HALT_COUNT) == 1
}

/// A renderer whose render waits for a pipeline that is never there, and whose
/// compute job builds [`KERNELS`] kernels, each for [`BUILD`], and looks for the
/// word to stop before the submission of each.
struct SlowKernels {
    time: Time,
    stop: Stop,
    /// The guest's memory, which holds the answer to the request.
    scene: Arc<std::sync::OnceLock<Scene>>,
    started: Arc<Mutex<Vec<Start>>>,
    /// When the compute job ended, and if it was stopped.
    computed: Arc<Mutex<Option<(u64, bool)>>>,
}

impl Renderer for SlowKernels {
    fn run(&mut self, job: &Job, _: &mut UserVm) -> Result<(), RenderError> {
        let start = Start {
            pipe: job.pipe,
            at: self.time.now(),
            answered: self.scene.get().is_some_and(has_answer),
        };
        self.started.lock().unwrap().push(start);
        match job.pipe {
            pipe::FRAGMENT => return Err(RenderError::Builds(Built::default())),
            pipe::VERTEX => return Ok(()),
            _ => {}
        }
        let mut stopped = false;
        for _ in 0..KERNELS {
            (0..BUILD / STEP).for_each(|_| self.time.step_of_a_job());
            stopped = self.stop.load(Ordering::SeqCst);
            if stopped {
                break;
            }
        }
        *self.computed.lock().unwrap() = Some((self.time.now(), stopped));
        match stopped {
            true => Err(RenderError::Stopped("the test's".into())),
            false => Ok(()),
        }
    }

    fn stop_by(&mut self, stop: Stop) {
        self.stop = stop;
    }
}

/// What came of a request.
struct Outcome {
    /// The time of the answer.
    answered: u64,
    /// Each start of a job on the queue of the other job.
    started: Vec<Start>,
    /// The end of the compute job before the answer, and if it was stopped.
    computed: Option<(u64, bool)>,
}

/// A render waits for its pipeline from 0 s on. A job of `pipe` comes at `other`,
/// and the driver asks for a halt at `asked`.
fn answer_of(pipe: u32, other: u64, asked: u64) -> Outcome {
    let time = Time::default();
    let started = Arc::<Mutex<Vec<Start>>>::default();
    let memory = Arc::<std::sync::OnceLock<Scene>>::default();
    let computed = Arc::<Mutex<Option<_>>>::default();
    let renderer = SlowKernels {
        time: time.clone(),
        stop: Stop::default(),
        scene: memory.clone(),
        started: started.clone(),
        computed: computed.clone(),
    };
    let (gpu, scene) = thread::gpu_on(Box::new(renderer), true);
    let of_renderer = Scene {
        memory: scene.memory.clone(),
    };
    assert!(memory.set(of_renderer).is_ok());
    let clock = time.clone();
    let clock = Arc::new(move || clock.now());
    gpu.lock().agx_function().unwrap().set_call_clock(clock);
    // The render waits for no stamp of the other job.
    let free = fuzzing::STAMPS + 4 * u64::from(fuzzing::FRAG_SLOT);
    scene.kwrite64(fuzzing::BARRIER + barrier::WAIT_STAMP, free);
    scene.kwrite32(fuzzing::BARRIER + barrier::WAIT_VALUE, scene.kread32(free));
    let which = scene.kick(pipe::FRAGMENT, fuzzing::FRAG_INFO, 2, fuzzing::FRAG_SLOT);
    doorbell(&mut gpu.lock(), which);
    eventually("the render waits for its pipeline", || {
        gpu.lock().agx_function().unwrap().state().queues.builds()
    });
    let (mut kicked, mut sent) = (false, false);
    let answered = loop {
        let now = time.now();
        assert!(now < 60 * SECOND, "the request has no answer");
        if !kicked && now >= other {
            kicked = true;
            let wptr = if pipe == pipe::COMPUTE {
                scene.compute_for_vertex();
                1
            } else {
                2
            };
            let which = scene.kick(pipe, fuzzing::VTX_INFO, wptr, fuzzing::VTX_SLOT);
            doorbell(&mut gpu.lock(), which);
        }
        if !sent && now >= asked {
            sent = true;
            send(&mut gpu.lock(), EP_DOORBELL, MSG_HALT << MSG_SHIFT);
        }
        gpu.lock().poll_firmware();
        time.looks.fetch_add(1, Ordering::SeqCst);
        if sent && has_answer(&scene) {
            break now;
        }
        if gpu.lock().agx_function().unwrap().flying() {
            std::thread::sleep(Duration::from_micros(50));
        } else {
            time.now.fetch_add(STEP, Ordering::SeqCst);
        }
    };
    let computed = *computed.lock().unwrap();
    time.over.store(true, Ordering::SeqCst);
    eventually("the other job runs after the answer", || {
        gpu.lock().poll_firmware();
        started.lock().unwrap().iter().any(|s| s.pipe == pipe)
    });
    let started = started.lock().unwrap();
    let started = started.iter().filter(|s| s.pipe == pipe);
    Outcome {
        answered,
        started: started.copied().collect(),
        computed,
    }
}

/// The panic: the driver asks for the render, and then a compute job comes that
/// runs for 12 s. The render fails at [`HALT_BUILDS_NS`], and for that it has to
/// start once more. So the compute job waits for the answer.
#[test]
fn a_compute_job_gets_not_in_front_of_the_answer_to_a_halt_request() {
    let asked = 5 * SECOND;
    let outcome = answer_of(pipe::COMPUTE, asked + STEP, asked);
    let limit = asked + HALT_BUILDS_NS;
    assert!(
        (limit..=limit + 2 * STEP).contains(&outcome.answered),
        "answered at {}",
        outcome.answered
    );
    assert_eq!(outcome.computed, None);
    assert_eq!(outcome.started.len(), 1);
    assert!(outcome.started[0].answered);
}

/// A render that comes soon after the request starts, for it is mostly short.
/// One that comes later waits for the answer.
#[test]
fn a_late_render_waits_for_the_answer_to_a_halt_request() {
    let asked = 5 * SECOND;
    let soon = asked + HALT_OTHERS_NS - STEP;
    let early = answer_of(pipe::VERTEX, soon, asked);
    assert_eq!(early.started.len(), 1);
    assert_eq!(early.started[0].at, soon);
    let late = answer_of(pipe::VERTEX, soon + STEP, asked);
    assert_eq!(late.started.len(), 1);
    assert!(late.started[0].at >= asked + HALT_BUILDS_NS);
}

/// A render waits for its pipeline when the driver asks for the compute job that
/// runs for 5 s. That job stops before its next submission, and a younger one
/// [`HALT_COMPUTE_NS`] later, because the driver can mean the render.
#[test]
fn a_halt_request_stops_the_compute_job_beside_a_render_that_waits() {
    for (start, asked, most) in [
        (STEP, 5 * SECOND + STEP, 0),
        (3 * SECOND, 5 * SECOND, HALT_COMPUTE_NS),
    ] {
        let outcome = answer_of(pipe::COMPUTE, start, asked);
        let (end, stopped) = outcome.computed.expect("the compute job ended");
        assert!(stopped);
        let most = asked + most + BUILD + 2 * STEP;
        assert!((asked..=most).contains(&end), "{start}: ended at {end}");
        assert!(outcome.answered <= asked + HALT_BUILDS_NS + 2 * STEP);
    }
}
