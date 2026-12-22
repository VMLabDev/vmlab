//! The recorder of the ANS2's commands (card #2927): a diagnosis aid that
//! is off unless `VMLAB_HV_ANS_RECORD` is `1`. It holds for each command
//! its queue, its tag, its opcode and the host times of the doorbell, of
//! the start on the worker, of the completion entry, of the interrupt and
//! of the head doorbell that consumed the entry. It logs counts and ages:
//! a line every [`PERIOD`], and one for each command that took longer than
//! [`SLOW`]. It never sees a block address or a byte of data.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

pub const ENV: &str = "VMLAB_HV_ANS_RECORD";
/// The commands that the ring keeps after they ended.
pub const RING: usize = 4096;
/// The time between two summaries.
pub const PERIOD: Duration = Duration::from_secs(1);
/// A command older than this at its end gets a line of its own.
pub const SLOW: Duration = Duration::from_secs(1);

/// One command. The times are host time since the recorder began.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub qid: u8,
    pub tag: u32,
    pub opcode: Option<u8>,
    pub cid: Option<u16>,
    /// The namespace, the count of blocks or ranges of an I/O command as it
    /// gives it (NLB or NR, from zero), and which PRPs of the TCB are zero.
    pub shape: Option<Shape>,
    /// The doorbell on the vCPU.
    pub submit: Duration,
    /// The first start on the worker.
    pub start: Option<Duration>,
    /// The entry in the completion queue, and its status.
    pub completion: Option<Duration>,
    pub status: u16,
    /// The interrupt line, high with this completion pending.
    pub interrupt: Option<Duration>,
    /// The head doorbell past the completion.
    pub consumed: Option<Duration>,
}

/// What a command asks for, without an address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    pub nsid: u32,
    pub count: u16,
    pub zero_prps: [bool; 2],
}

#[derive(Default)]
struct Log {
    /// The commands that the guest has not consumed, oldest first.
    open: VecDeque<Entry>,
    ring: VecDeque<Entry>,
    submitted: u64,
    completed: u64,
    consumed: u64,
    failed: u64,
    resets: u64,
    line_high: Option<Duration>,
    raises: u64,
}

pub struct Recorder {
    began: Instant,
    log: Mutex<Log>,
}

/// The state of the commands at one time: counts and ages.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub submitted: u64,
    pub completed: u64,
    pub consumed: u64,
    pub failed: u64,
    pub resets: u64,
    pub raises: u64,
    /// The count and the oldest age of the commands that the worker has not
    /// started, of those that started and have no completion, and of the
    /// completions that the guest has not consumed.
    pub queued: (usize, Duration),
    pub running: (usize, Duration),
    pub posted: (usize, Duration),
    /// How long the interrupt line has been high.
    pub line_high: Option<Duration>,
    /// Of the ring: the longest wait for the worker, run and wait for the
    /// guest.
    pub longest: [Duration; 3],
}

impl Recorder {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            began: Instant::now(),
            log: Mutex::default(),
        })
    }

    /// The recorder that the environment asks for, with the thread that
    /// logs its summaries. The thread ends with the recorder.
    pub fn from_env() -> Option<Arc<Self>> {
        if std::env::var(ENV).as_deref() != Ok("1") {
            return None;
        }
        let recorder = Self::new();
        let weak = Arc::downgrade(&recorder);
        let spawned = std::thread::Builder::new()
            .name("apple-ans-rec".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(PERIOD);
                    let Some(recorder) = weak.upgrade() else {
                        return;
                    };
                    log::warn!("ans recorder: {}", recorder.summary().line(recorder.now()));
                }
            });
        if let Err(error) = spawned {
            log::warn!("ans recorder: no thread: {error}");
        }
        Some(recorder)
    }

    fn now(&self) -> Duration {
        self.began.elapsed()
    }

    /// A tag written to a linear doorbell.
    pub fn submit(&self, qid: usize, tag: u32) {
        let mut log = self.log.lock();
        let submit = self.now();
        log.submitted += 1;
        log.open.push_back(Entry {
            qid: qid as u8,
            tag,
            opcode: None,
            cid: None,
            shape: None,
            submit,
            start: None,
            completion: None,
            status: 0,
            interrupt: None,
            consumed: None,
        });
    }

    /// The worker takes the command at `tag`. A command that waits for a
    /// flush or for room starts more than once, and the first counts.
    pub fn start(&self, qid: usize, tag: u32, opcode: u8, cid: u16, shape: Shape) {
        let mut log = self.log.lock();
        let now = self.now();
        if let Some(entry) = log
            .open
            .iter_mut()
            .find(|e| usize::from(e.qid) == qid && e.tag == tag && e.completion.is_none())
        {
            entry.start.get_or_insert(now);
            entry.opcode = Some(opcode);
            entry.cid = Some(cid);
            entry.shape = Some(shape);
        }
        if qid == 0 {
            log::warn!(
                "ans recorder: {:.3} s: admin command {opcode:#04x}, tag {tag}",
                now.as_secs_f64()
            );
        }
    }

    /// The completion entry of command `cid` is in guest memory.
    pub fn complete(&self, qid: usize, cid: u16, status: u16) {
        let mut log = self.log.lock();
        let now = self.now();
        log.completed += 1;
        if status != 0 {
            log.failed += 1;
        }
        let high = log.line_high.is_some();
        if let Some(entry) = log
            .open
            .iter_mut()
            .find(|e| usize::from(e.qid) == qid && e.cid == Some(cid) && e.completion.is_none())
        {
            entry.completion = Some(now);
            entry.status = status;
            entry.interrupt = high.then_some(now);
            if status != 0 {
                log::warn!("ans recorder: failed: {}, {:?}", entry.line(), entry.shape);
            }
        }
    }

    /// The level of the interrupt line.
    pub fn line(&self, high: bool) {
        let mut log = self.log.lock();
        let now = self.now();
        if !high {
            log.line_high = None;
            return;
        }
        if log.line_high.is_none() {
            log.line_high = Some(now);
            log.raises += 1;
        }
        for entry in &mut log.open {
            if entry.completion.is_some() {
                entry.interrupt.get_or_insert(now);
            }
        }
    }

    /// The head doorbell of queue `qid` consumed `count` entries.
    pub fn consume(&self, qid: usize, count: u32) {
        let mut log = self.log.lock();
        let now = self.now();
        for _ in 0..count {
            // Completions are consumed in the order of their entries.
            let Some(at) = log
                .open
                .iter()
                .enumerate()
                .filter(|(_, e)| usize::from(e.qid) == qid)
                .filter_map(|(at, e)| Some((e.completion?, at)))
                .min()
                .map(|(_, at)| at)
            else {
                return;
            };
            let Some(mut entry) = log.open.remove(at) else {
                return;
            };
            entry.consumed = Some(now);
            log.consumed += 1;
            if now - entry.submit >= SLOW {
                log::warn!("ans recorder: slow: {}", entry.line());
            }
            if log.ring.len() == RING {
                log.ring.pop_front();
            }
            log.ring.push_back(entry);
        }
    }

    /// The controller was disabled: its commands are gone.
    pub fn reset(&self) {
        let mut log = self.log.lock();
        log.resets += 1;
        let now = self.now();
        log::warn!(
            "ans recorder: {:.3} s: the controller is disabled with {} commands open",
            now.as_secs_f64(),
            log.open.len()
        );
        for entry in log.open.drain(..) {
            if now - entry.submit >= SLOW {
                log::warn!("ans recorder: dropped: {}", entry.line());
            }
        }
    }

    /// The commands that ended, oldest first.
    pub fn ring(&self) -> Vec<Entry> {
        self.log.lock().ring.iter().cloned().collect()
    }

    pub fn summary(&self) -> Summary {
        let log = self.log.lock();
        let now = self.now();
        let mut summary = Summary {
            submitted: log.submitted,
            completed: log.completed,
            consumed: log.consumed,
            failed: log.failed,
            resets: log.resets,
            raises: log.raises,
            line_high: log.line_high.map(|since| now - since),
            ..Summary::default()
        };
        let count = |(n, oldest): &mut (usize, Duration), since: Duration| {
            *n += 1;
            *oldest = (*oldest).max(now - since);
        };
        for entry in &log.open {
            match (entry.start, entry.completion) {
                (_, Some(completion)) => count(&mut summary.posted, completion),
                (Some(start), None) => count(&mut summary.running, start),
                (None, None) => count(&mut summary.queued, entry.submit),
            }
        }
        for entry in &log.ring {
            let (Some(start), Some(completion), Some(consumed)) =
                (entry.start, entry.completion, entry.consumed)
            else {
                continue;
            };
            for (longest, took) in summary.longest.iter_mut().zip([
                start - entry.submit,
                completion - start,
                consumed - completion,
            ]) {
                *longest = (*longest).max(took);
            }
        }
        summary
    }
}

impl Entry {
    /// The command as a line: its opcode and its times in milliseconds
    /// after its doorbell.
    fn line(&self) -> String {
        let after = |time: Option<Duration>| {
            time.map_or("never".into(), |t| {
                format!("{} ms", (t - self.submit).as_millis())
            })
        };
        format!(
            "queue {} tag {} opcode {} doorbell at {:.3} s, start {}, completion {}, interrupt {}, consumed {}, status {:#x}",
            self.qid,
            self.tag,
            self.opcode
                .map_or("unknown".into(), |opcode| format!("{opcode:#04x}")),
            self.submit.as_secs_f64(),
            after(self.start),
            after(self.completion),
            after(self.interrupt),
            after(self.consumed),
            self.status,
        )
    }
}

impl Summary {
    fn line(&self, now: Duration) -> String {
        let group =
            |(n, oldest): (usize, Duration)| format!("{n} oldest {} ms", oldest.as_millis());
        format!(
            "{:.1} s: submitted {} completed {} consumed {} failed {} resets {} raises {}; queued {}; running {}; posted {}; line {}; longest of the ring: queue {} ms, run {} ms, guest {} ms",
            now.as_secs_f64(),
            self.submitted,
            self.completed,
            self.consumed,
            self.failed,
            self.resets,
            self.raises,
            group(self.queued),
            group(self.running),
            group(self.posted),
            self.line_high
                .map_or("low".into(), |t| format!("high {} ms", t.as_millis())),
            self.longest[0].as_millis(),
            self.longest[1].as_millis(),
            self.longest[2].as_millis(),
        )
    }
}
