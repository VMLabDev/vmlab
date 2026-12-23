//! The recorder of the ANS2's commands (card #2927). It holds for each
//! command its queue, its tag, its opcode and the host times of the
//! doorbell, of the start on the worker, of the completion entry, of the
//! interrupt and of the head doorbell that consumed the entry. It never sees
//! a block address or a byte of data.
//!
//! It is always on (card #3047): when a command is open for [`STUCK`], one
//! line names each open command with its age and what it waits for, and one
//! more gives the times of that command at its end. The boots of that card
//! fit a driver of macOS that panics when it finds a command open at every
//! look for about a minute, also when it is not the same one each time. This
//! is an inference, and no source for it is known.
//!
//! With `VMLAB_HV_ANS_RECORD` as `1` it logs counts and ages too: a line
//! every [`PERIOD`], one for each command that took longer than [`SLOW`],
//! and one for each flush (card #2996), and the counts of the flushes, of
//! their syncs, and of the reads and writes that ran beside one.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use crate::nvme::{CommandRecorder, Shape};

pub const ENV: &str = "VMLAB_HV_ANS_RECORD";
/// The commands that the ring keeps after they ended.
pub const RING: usize = 4096;
/// The time between two looks at the open commands, and two summaries.
pub const PERIOD: Duration = Duration::from_secs(1);
/// A command older than this at its end gets a line of its own.
pub const SLOW: Duration = Duration::from_secs(1);

/// A command open for this long is named in the log.
pub const STUCK: Duration = Duration::from_secs(20);

const FLUSH: u8 = 0x00;
const READ: u8 = 0x02;
/// The admin command that the controller holds until it has an event.
const ASYNC_EVENT: u8 = 0x0c;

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
    /// Of a flush: the other commands but reads that started since the flush
    /// before it, and those of them with FUA.
    pub writes: (u64, u64),
    /// The log has named it as open for [`STUCK`].
    named: bool,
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
    /// The commands but reads since the last flush, and those with FUA.
    writes: (u64, u64),
    /// The start of the sync of the image that runs.
    syncing: Option<Duration>,
}

pub struct Recorder {
    began: Instant,
    /// Log the summaries, the slow commands and the flushes.
    verbose: bool,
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
    /// A recorder with no thread, which logs what `verbose` asks for.
    pub fn new(verbose: bool) -> Arc<Self> {
        Arc::new(Self {
            began: Instant::now(),
            verbose,
            log: Mutex::default(),
        })
    }

    /// The recorder of a machine, with the thread that looks for open
    /// commands and, when the environment asks for it, logs the summaries.
    /// The thread ends with the recorder.
    pub fn from_env() -> Arc<Self> {
        let recorder = Self::new(std::env::var(ENV).as_deref() == Ok("1"));
        let weak = Arc::downgrade(&recorder);
        let spawned = std::thread::Builder::new()
            .name("apple-ans-rec".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(PERIOD);
                    let Some(recorder) = weak.upgrade() else {
                        return;
                    };
                    if let Some(line) = recorder.stuck(recorder.now()) {
                        log::warn!("ans recorder: {line}");
                    }
                    if recorder.verbose {
                        log::warn!("ans recorder: {}", recorder.summary().line(recorder.now()));
                    }
                }
            });
        if let Err(error) = spawned {
            log::warn!("ans recorder: no thread: {error}");
        }
        recorder
    }

    /// Every open command at the time `now`, in one line, when one of them has
    /// been open for [`STUCK`] and no line has named it yet.
    pub(super) fn stuck(&self, now: Duration) -> Option<String> {
        let mut log = self.log.lock();
        let is_stuck = |e: &Entry| {
            now.saturating_sub(e.submit) >= STUCK && !(e.qid == 0 && e.opcode == Some(ASYNC_EVENT))
        };
        if !log.open.iter().any(|e| is_stuck(e) && !e.named) {
            return None;
        }
        for entry in &mut log.open {
            entry.named |= is_stuck(entry);
        }
        let ago = |since: Duration| now.saturating_sub(since).as_secs_f64();
        let open: Vec<String> = log.open.iter().map(|e| e.state(now)).collect();
        Some(format!(
            "{:.1} s: a command is open for more than {} s. {}. The interrupt line is {}. Open: {}",
            now.as_secs_f64(),
            STUCK.as_secs(),
            log.syncing
                .map_or("No sync of the image runs".into(), |since| {
                    format!("A sync of the image runs for {:.1} s", ago(since))
                }),
            log.line_high.map_or("low".into(), |since| format!(
                "high for {:.1} s",
                ago(since)
            )),
            open.join("; "),
        ))
    }

    /// The doorbell of `tag` started no command.
    pub fn ignored(&self, qid: usize, tag: u32) {
        let mut log = self.log.lock();
        if let Some(at) = log
            .open
            .iter()
            .rposition(|e| usize::from(e.qid) == qid && e.tag == tag && e.start.is_none())
        {
            log.open.remove(at);
        }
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
            writes: (0, 0),
            named: false,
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
        let writes = log.writes;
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
                if qid != 0 && opcode == FLUSH {
                    entry.writes = writes;
                }
            }
            entry.opcode = Some(opcode);
            entry.cid = Some(cid);
            entry.shape = Some(shape);
        }
        if first && qid != 0 && opcode == FLUSH {
            log.flushes.count += 1;
            log.flushes.behind += u64::from(flush_open);
            log.writes = (0, 0);
        } else if first && qid != 0 && opcode != READ {
            log.writes.0 += 1;
            log.writes.1 += u64::from(shape.fua);
        }
        if qid == 0 && self.verbose {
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
                    if self.verbose {
                        log::warn!(
                            "ans recorder: flush: doorbell at {:.3} s, {} ms, after {} writes, {} with FUA{}",
                            entry.submit.as_secs_f64(),
                            took.as_millis(),
                            entry.writes.0,
                            entry.writes.1,
                            if entry.beside_flush {
                                ", behind a flush"
                            } else {
                                ""
                            }
                        );
                    }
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
            if status != 0 && self.verbose {
                log::warn!("ans recorder: failed: {}, {:?}", entry.line(), entry.shape);
            }
        }
        log.flushes = flushes;
    }

    /// A sync of the image begins.
    fn syncing(&self) {
        let mut log = self.log.lock();
        log.syncing = Some(self.now());
    }

    /// A sync of the image returned after `took`.
    fn synced(&self, took: Duration) {
        let mut log = self.log.lock();
        log.syncing = None;
        let flushes = &mut log.flushes;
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
            if entry.named || (self.verbose && now - entry.submit >= SLOW) {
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
        if self.verbose {
            log::warn!(
                "ans recorder: {:.3} s: the controller is disabled with {} commands open",
                now.as_secs_f64(),
                log.open.len()
            );
        }
        for entry in log.open.drain(..) {
            if entry.named || (self.verbose && now - entry.submit >= SLOW) {
                log::warn!("ans recorder: dropped: {}", entry.line());
            }
        }
    }

    /// The machine has the state of a snapshot, whose commands the recorder
    /// has not seen.
    fn forget(&self) {
        self.log.lock().open.clear();
    }
}

impl Entry {
    /// The command as open at the time `now`: its age and what it waits for.
    fn state(&self, now: Duration) -> String {
        let ago = |since: Duration| now.saturating_sub(since).as_secs_f64();
        let waits = match (self.start, self.completion) {
            (_, Some(at)) => format!("completed {:.1} s ago, not taken by the guest", ago(at)),
            (Some(_), None) => "runs on the disk image".into(),
            (None, None) => "not taken by the worker".into(),
        };
        format!(
            "queue {} tag {} opcode {} for {:.1} s, {waits}",
            self.qid,
            self.tag,
            self.opcode
                .map_or("unknown".into(), |opcode| format!("{opcode:#04x}")),
            ago(self.submit),
        )
    }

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
