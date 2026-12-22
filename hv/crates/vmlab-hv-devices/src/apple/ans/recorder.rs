//! The recorder of the ANS2's commands (card #2927): a diagnosis aid that
//! is off unless `VMLAB_HV_ANS_RECORD` is `1`. It holds for each command
//! its queue, its tag, its opcode and the host times of the doorbell, of
//! the start on the worker, of the completion entry, of the interrupt and
//! of the head doorbell that consumed the entry. It logs counts and ages:
//! a line every [`PERIOD`], and one for each command that took longer than
//! [`SLOW`], and one for each flush (card #2996), and it counts the
//! flushes, their syncs, and the reads and writes that ran beside one. It never sees a block address or a byte of data.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use crate::nvme::{CommandRecorder, Shape};

pub const ENV: &str = "VMLAB_HV_ANS_RECORD";
/// The commands that the ring keeps after they ended.
pub const RING: usize = 4096;
/// The time between two summaries.
pub const PERIOD: Duration = Duration::from_secs(1);
/// A command older than this at its end gets a line of its own.
pub const SLOW: Duration = Duration::from_secs(1);

const FLUSH: u8 = 0x00;
const READ: u8 = 0x02;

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
    /// Another flush was open at its first start.
    pub beside_flush: bool,
}

/// The flushes and what ran beside them (card #2996).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flushes {
    /// The flushes that started, and of them those that came while another
    /// was open.
    pub count: u64,
    pub behind: u64,
    /// The time from the doorbell of a flush to its completion: the sum and
    /// the longest.
    pub time: Duration,
    pub longest: Duration,
    /// The syncs of the image that ended: the count, the sum of their times
    /// and the longest.
    pub syncs: u64,
    pub sync_time: Duration,
    pub sync_longest: Duration,
    /// The reads, and then the other commands but flushes, that started
    /// while a flush was open: the count and the longest time from the
    /// doorbell to the completion.
    pub reads: (u64, Duration),
    pub writes: (u64, Duration),
}

#[derive(Default)]
struct Log {
    flushes: Flushes,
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
    pub flushes: Flushes,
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
            beside_flush: false,
        });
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
            flushes: log.flushes,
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

impl CommandRecorder for Recorder {
    /// The worker takes the command at `tag`. A command that waits for a
    /// flush or for room starts more than once, and the first counts.
    fn start(&self, qid: usize, tag: u32, opcode: u8, cid: u16, shape: Shape) {
        let mut log = self.log.lock();
        let now = self.now();
        let flush_open = log
            .open
            .iter()
            .any(|e| e.qid != 0 && e.opcode == Some(FLUSH) && e.completion.is_none());
        let mut first = false;
        if let Some(entry) = log
            .open
            .iter_mut()
            .find(|e| usize::from(e.qid) == qid && e.tag == tag && e.completion.is_none())
        {
            first = entry.start.is_none();
            if first {
                entry.start = Some(now);
                entry.beside_flush = flush_open;
            }
            entry.opcode = Some(opcode);
            entry.cid = Some(cid);
            entry.shape = Some(shape);
        }
        if first && qid != 0 && opcode == FLUSH {
            log.flushes.count += 1;
            log.flushes.behind += u64::from(flush_open);
        }
        if qid == 0 {
            log::warn!(
                "ans recorder: {:.3} s: admin command {opcode:#04x}, tag {tag}",
                now.as_secs_f64()
            );
        }
    }

    /// The completion entry of command `cid` is in guest memory.
    fn complete(&self, qid: usize, cid: u16, status: u16) {
        let mut log = self.log.lock();
        let now = self.now();
        log.completed += 1;
        if status != 0 {
            log.failed += 1;
        }
        let high = log.line_high.is_some();
        let mut flushes = log.flushes;
        if let Some(entry) = log
            .open
            .iter_mut()
            .find(|e| usize::from(e.qid) == qid && e.cid == Some(cid) && e.completion.is_none())
        {
            entry.completion = Some(now);
            entry.status = status;
            entry.interrupt = high.then_some(now);
            let took = now - entry.submit;
            match entry.opcode {
                Some(FLUSH) if qid != 0 => {
                    flushes.time += took;
                    flushes.longest = flushes.longest.max(took);
                    log::warn!(
                        "ans recorder: flush: doorbell at {:.3} s, {} ms{}",
                        entry.submit.as_secs_f64(),
                        took.as_millis(),
                        if entry.beside_flush {
                            ", behind a flush"
                        } else {
                            ""
                        }
                    );
                }
                Some(opcode) if qid != 0 && entry.beside_flush => {
                    let (count, longest) = if opcode == READ {
                        &mut flushes.reads
                    } else {
                        &mut flushes.writes
                    };
                    *count += 1;
                    *longest = (*longest).max(took);
                }
                _ => {}
            }
            if status != 0 {
                log::warn!("ans recorder: failed: {}, {:?}", entry.line(), entry.shape);
            }
        }
        log.flushes = flushes;
    }

    /// A sync of the image returned after `took`.
    fn synced(&self, took: Duration) {
        let flushes = &mut self.log.lock().flushes;
        flushes.syncs += 1;
        flushes.sync_time += took;
        flushes.sync_longest = flushes.sync_longest.max(took);
    }

    /// The level of the interrupt line.
    fn line(&self, high: bool) {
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
    fn consume(&self, qid: usize, count: u32) {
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
    fn reset(&self) {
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
            "{:.1} s: submitted {} completed {} consumed {} failed {} resets {} raises {}; queued {}; running {}; posted {}; line {}; longest of the ring: queue {} ms, run {} ms, guest {} ms; flushes {} behind {} time {} ms longest {} ms; syncs {} time {} ms longest {} ms; beside a flush: reads {} longest {} ms, others {} longest {} ms",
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
            self.flushes.count,
            self.flushes.behind,
            self.flushes.time.as_millis(),
            self.flushes.longest.as_millis(),
            self.flushes.syncs,
            self.flushes.sync_time.as_millis(),
            self.flushes.sync_longest.as_millis(),
            self.flushes.reads.0,
            self.flushes.reads.1.as_millis(),
            self.flushes.writes.0,
            self.flushes.writes.1.as_millis(),
        )
    }
}
