//! The watcher of the vCPUs of an emulated machine (macos-m1 card #3655): for
//! each vCPU what it did in the last seconds, by its own record
//! (`vmlab_hv_tcg_aarch64::track`) and by what the host says of its thread.
//!
//! Each `EVERY` a thread reads `/proc/self/task/<id>/schedstat` of each vCPU:
//! the time that it ran, and the time that it was ready and the host had no
//! CPU for it. What is left of a period in which the vCPU was to run
//! is time that the thread slept: in a lock of this program, in a fault of a
//! host page, or in the kernel, whose name for the place is noted.
//!
//! A gap is a vCPU that worked for less than `RAN_NS` in `GAP_NS`, or that
//! did one thing outside the guest's code for `GAP_NS`. Turning in a wait for
//! another vCPU is no work, and neither is time in the host's kernel: both
//! use a host CPU, and the vCPU takes no mail in the kernel. Each gap is one
//! line of the log at `info`. A vCPU that waits because the guest asked for
//! it, that is off, or whose machine does not run is no gap.
//!
//! The last `KEEP_NS` are written when a vCPU comes to an instruction that no
//! CPU has, which is how a panic of the guest ends (`Track::ask`), when the
//! watchdog resets the machine, and when the machine ends.
//!
//! The watcher notes its own gaps too. When it slept for the same time as the
//! vCPUs, the whole process stood, and not one thread.

use std::collections::VecDeque;
use std::fs::File;
use std::os::unix::fs::FileExt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use vmlab_hv_tcg_aarch64::track::{Slow, Track, What};

/// The time between two looks.
const EVERY: Duration = Duration::from_millis(10);
/// How much a report goes back.
const KEEP_NS: u64 = 4_000_000_000;
/// The window of a gap, and the most that a vCPU runs in one.
const GAP_NS: u64 = 50_000_000;
const RAN_NS: u64 = 10_000_000;
/// The reports that vCPUs can ask for, and the longest device pages of one.
const ASKED: u64 = 8;
const SLOW: usize = 12;
/// The samples of a report are put together for this long.
const PART_NS: u64 = 50_000_000;

/// What one look found. The counts grow from the start of the thread.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Sample {
    /// The time of the tracks.
    at: u64,
    /// The time that the thread ran.
    ran: u64,
    /// The time that it was ready to run and did not.
    ready: u64,
    /// The time that it ran in the host's kernel, in steps of 10 ms.
    kernel: u64,
    /// The faults of host pages that waited for a disk.
    faults: u64,
    /// How long it does what it does now, when that is not the guest's code.
    stay: u64,
    /// `Track::spent` of each reason, with the stay that goes on.
    spent: [u64; What::COUNT],
    /// Where in the kernel the thread slept, when it slept for most of the
    /// time since the look before.
    place: Option<String>,
}

impl Sample {
    /// The time in which the vCPU was not to run (`What::waits`).
    fn waited(&self) -> u64 {
        What::ALL
            .iter()
            .filter(|what| what.waits())
            .map(|what| self.spent[*what as usize])
            .sum()
    }
}

/// What a vCPU did between two samples.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Period {
    from: u64,
    long: u64,
    ran: u64,
    ready: u64,
    waited: u64,
    kernel: u64,
    faults: u64,
    /// `Sample::stay` of the new sample.
    stay: u64,
    spent: [u64; What::COUNT],
    /// `Sample::place` of the new sample.
    place: Option<String>,
}

impl Period {
    fn between(old: &Sample, new: &Sample) -> Self {
        Self {
            from: old.at,
            long: new.at.saturating_sub(old.at),
            ran: new.ran.saturating_sub(old.ran),
            ready: new.ready.saturating_sub(old.ready),
            waited: new.waited().saturating_sub(old.waited()),
            kernel: new.kernel.saturating_sub(old.kernel),
            faults: new.faults.saturating_sub(old.faults),
            stay: new.stay,
            place: new.place.clone(),
            spent: std::array::from_fn(|n| new.spent[n].saturating_sub(old.spent[n])),
        }
    }

    /// The time that the thread slept while the vCPU was to run.
    fn slept(&self) -> u64 {
        self.long
            .saturating_sub(self.ran + self.ready + self.waited)
    }

    /// The time that the thread turned in a wait for another vCPU.
    fn turned(&self) -> u64 {
        [What::Broadcast, What::Claim, What::Part]
            .iter()
            .map(|what| self.spent[*what as usize])
            .sum()
    }

    /// The vCPU was to run and the guest got hardly anything.
    fn is_gap(&self) -> bool {
        let worked = self.ran.saturating_sub(self.turned() + self.kernel);
        self.long >= GAP_NS && (self.waited + worked < RAN_NS || self.stay >= GAP_NS)
    }

    fn line(&self) -> String {
        let ms = |ns: u64| ns as f64 / 1e6;
        let mut line = format!(
            "{:.0} ms: ran {:.1}, ready without a host CPU {:.1}, slept {:.1}, not to run {:.1}",
            ms(self.long),
            ms(self.ran),
            ms(self.ready),
            ms(self.slept()),
            ms(self.waited)
        );
        for what in What::ALL {
            let spent = self.spent[what as usize];
            if spent >= 1_000_000 {
                line += &format!(", {} {:.1}", what.name(), ms(spent));
            }
        }
        if self.kernel > 0 {
            line += &format!(", in the kernel {:.0}", ms(self.kernel));
        }
        if self.faults > 0 {
            line += &format!(", {} faults from a disk", self.faults);
        }
        if let Some(place) = &self.place {
            line += &format!(", asleep in {place}");
        }
        line
    }
}

/// The two times of a `schedstat`.
fn schedstat(text: &str) -> Option<(u64, u64)> {
    let mut words = text.split_ascii_whitespace();
    Some((words.next()?.parse().ok()?, words.next()?.parse().ok()?))
}

/// The major faults in a `stat`, whose second word is a name that can hold
/// anything, and the time in the kernel.
fn faults_and_kernel(text: &str) -> Option<(u64, u64)> {
    /// `stat` counts in 1/100 s.
    const TICK_NS: u64 = 10_000_000;
    let (_, words) = text.rsplit_once(')')?;
    let mut words = words.split_ascii_whitespace();
    let faults = words.nth(9)?.parse().ok()?;
    let ticks: u64 = words.nth(2)?.parse().ok()?;
    Some((faults, ticks * TICK_NS))
}

/// Which mapping of `maps` holds the code address in a `syscall`, and where in
/// it. The last word of that file is the address, for a thread that sleeps.
fn code_place(syscall: &str, maps: &str) -> Option<String> {
    let hex = |text: &str| u64::from_str_radix(text.trim_start_matches("0x"), 16).ok();
    let mut words = syscall.split_ascii_whitespace();
    let at = hex(words
        .nth(2)
        .and(syscall.split_ascii_whitespace().next_back())?)?;
    maps.lines().find_map(|line| {
        let mut words = line.split_ascii_whitespace();
        let (from, to) = words.next()?.split_once('-')?;
        let (from, to) = (hex(from)?, hex(to)?);
        let file = hex(words.nth(1)?)?;
        let name = words.nth(2).unwrap_or("memory without a name");
        let name = name.rsplit('/').next().unwrap_or(name);
        (from..to)
            .contains(&at)
            .then(|| format!("{name} at {:#x}", at - from + file))
    })
}

/// The files of one thread in `/proc`.
struct Files {
    schedstat: File,
    stat: File,
    wchan: File,
    /// Not on a host that does not have it.
    syscall: Option<File>,
}

impl Files {
    fn open(thread: u64) -> std::io::Result<Self> {
        let open = |name| File::open(format!("/proc/self/task/{thread}/{name}"));
        Ok(Self {
            schedstat: open("schedstat")?,
            stat: open("stat")?,
            wchan: open("wchan")?,
            syscall: open("syscall").ok(),
        })
    }

    fn read<T>(file: &File, of: impl FnOnce(&str) -> Option<T>) -> Option<T> {
        let mut text = [0; 512];
        let len = file.read_at(&mut text, 0).ok()?;
        of(std::str::from_utf8(&text[..len]).ok()?)
    }
}

/// One vCPU as the watcher sees it.
struct Seen {
    track: &'static Track,
    files: Option<Files>,
    samples: VecDeque<Sample>,
    /// The end of the last gap that has a line.
    said: u64,
}

impl Seen {
    fn look(&mut self) {
        if self.files.is_none() {
            let Some(thread) = self.track.thread() else {
                return;
            };
            self.files = Files::open(thread).ok();
        }
        let Some(files) = &self.files else {
            return;
        };
        let Some((ran, ready)) = Files::read(&files.schedstat, schedstat) else {
            return;
        };
        let at = self.track.now();
        let mut spent = What::ALL.map(|what| self.track.spent(what));
        let (what, _, since) = self.track.doing();
        let stay = at.saturating_sub(since);
        spent[what as usize] += stay;
        let (faults, kernel) = Files::read(&files.stat, faults_and_kernel).unwrap_or_else(|| {
            self.samples
                .back()
                .map_or((0, 0), |old| (old.faults, old.kernel))
        });
        let mut sample = Sample {
            at,
            ran,
            ready,
            kernel,
            faults,
            stay: if matches!(what, What::Loop | What::Guest) || what.waits() {
                0
            } else {
                stay
            },
            spent,
            place: None,
        };
        if let Some(old) = self.samples.back() {
            let period = Period::between(old, &sample);
            if period.slept() > period.long / 2 {
                // `0`: the thread runs again.
                sample.place = Files::read(&files.wchan, |name| {
                    Some(name.to_owned()).filter(|name| name != "0")
                });
                // A lock of ours and a nap say enough by themselves. For a
                // page fault the code says whether the guest's access or this
                // program waits for the page.
                if let Some(place) = &mut sample.place
                    && !place.starts_with("futex")
                    && !place.starts_with("hrtimer")
                    && let Some(syscall) = &files.syscall
                    && let Some(code) = Files::read(syscall, |text| {
                        code_place(text, &std::fs::read_to_string("/proc/self/maps").ok()?)
                    })
                {
                    *place += &format!(" called by {code}");
                }
            }
        }
        self.samples.push_back(sample);
        while self
            .samples
            .front()
            .is_some_and(|old| at.saturating_sub(old.at) > KEEP_NS)
        {
            self.samples.pop_front();
        }
    }

    /// The gap that ends now, once for each `GAP_NS`.
    fn gap(&mut self) -> Option<Period> {
        let new = self.samples.back()?;
        let old = self
            .samples
            .iter()
            .rev()
            .find(|old| new.at.saturating_sub(old.at) >= GAP_NS)?;
        let period = Period::between(old, new);
        if old.at < self.said || !period.is_gap() {
            return None;
        }
        self.said = new.at;
        Some(period)
    }

    /// The samples put together to parts of `PART_NS`.
    fn parts(&self) -> Vec<Period> {
        let mut parts = Vec::new();
        let mut first = self.samples.front();
        for sample in &self.samples {
            if let Some(old) = first
                && sample.at.saturating_sub(old.at) >= PART_NS
            {
                parts.push(Period::between(old, sample));
                first = Some(sample);
            }
        }
        parts
    }
}

/// A time in which the watcher itself did not look.
#[derive(Clone, Copy, Debug)]
struct Blind {
    from: u64,
    long: u64,
    /// The part in which its thread was ready and had no host CPU.
    ready: u64,
}

/// What the watcher knows of itself.
#[derive(Default)]
struct Own {
    stat: Option<File>,
    /// The time and the waits for a host CPU at the last look.
    last: Option<(u64, u64)>,
    blind: VecDeque<Blind>,
}

impl Own {
    /// Note a look at `at`, and say how long there was none before it when
    /// that was a gap.
    fn look(&mut self, at: u64) -> Option<Blind> {
        if self.stat.is_none() {
            self.stat = File::open("/proc/thread-self/schedstat").ok();
        }
        let ready = self
            .stat
            .as_ref()
            .and_then(|file| Files::read(file, schedstat))
            .map_or(0, |(_, ready)| ready);
        let (last, before) = self.last.replace((at, ready)).unwrap_or((at, ready));
        let long = at.saturating_sub(last);
        if long < GAP_NS {
            return None;
        }
        let blind = Blind {
            from: last,
            long,
            ready: ready.saturating_sub(before),
        };
        while self
            .blind
            .front()
            .is_some_and(|old| at.saturating_sub(old.from) > KEEP_NS)
        {
            self.blind.pop_front();
        }
        self.blind.push_back(blind);
        Some(blind)
    }
}

/// The watcher of one machine. Its thread ends when the last owner goes.
pub struct Stall {
    tracks: Vec<&'static Track>,
    seen: Mutex<Vec<Seen>>,
    /// The system counter of the guest, which its panic names.
    counter: Box<dyn Fn() -> u64 + Send + Sync>,
    gaps: AtomicU64,
    own: Mutex<Own>,
    asked: AtomicU64,
}

impl Stall {
    /// The watcher of `cpus` vCPUs, and its thread.
    pub fn start(cpus: usize, counter: impl Fn() -> u64 + Send + Sync + 'static) -> Arc<Self> {
        let origin = Instant::now();
        let tracks: Vec<_> = (0..cpus).map(|_| Track::new(origin)).collect();
        let stall = Arc::new(Self {
            seen: Mutex::new(
                tracks
                    .iter()
                    .map(|track| Seen {
                        track,
                        files: None,
                        samples: VecDeque::new(),
                        said: 0,
                    })
                    .collect(),
            ),
            tracks,
            counter: Box::new(counter),
            gaps: AtomicU64::new(0),
            own: Mutex::default(),
            asked: AtomicU64::new(0),
        });
        let watched = Arc::downgrade(&stall);
        let thread = std::thread::Builder::new()
            .name("vcpu-watch".into())
            .spawn(move || Self::run(&watched));
        if let Err(error) = thread {
            log::warn!("the vCPUs run without their watcher: {error}");
        }
        stall
    }

    /// The record of vCPU `id`.
    pub fn track(&self, id: usize) -> &'static Track {
        self.tracks[id]
    }

    /// The gaps so far.
    #[cfg(test)]
    pub(crate) fn gaps(&self) -> u64 {
        self.gaps.load(Ordering::Relaxed)
    }

    fn run(watched: &Weak<Self>) {
        while let Some(stall) = watched.upgrade() {
            stall.look();
            drop(stall);
            std::thread::sleep(EVERY);
        }
    }

    fn look(&self) {
        if let Some(track) = self.tracks.first()
            && let Some(blind) = self.own.lock().look(track.now())
        {
            log::info!(
                "the watcher of the vCPUs did not look for {:.0} ms, {:.0} ms of it without a host CPU",
                blind.long as f64 / 1e6,
                blind.ready as f64 / 1e6
            );
        }
        let mut gaps = Vec::new();
        for (id, seen) in self.seen.lock().iter_mut().enumerate() {
            seen.look();
            if let Some(gap) = seen.gap() {
                gaps.push((id, gap, seen.track.doing()));
            }
        }
        for (id, gap, (what, detail, _)) in gaps {
            self.gaps.fetch_add(1, Ordering::Relaxed);
            log::info!(
                "vcpu {id}: did not run, at counter {}: {}; now {} {detail:#x}",
                (self.counter)(),
                gap.line(),
                what.name()
            );
        }
        // Each vCPU has its own flag, and all of them are read.
        let asked = self.tracks.iter().filter(|t| t.take_asked()).count();
        if asked > 0 && self.asked.fetch_add(1, Ordering::Relaxed) < ASKED {
            self.report(log::Level::Warn);
        }
    }

    /// Write what the vCPUs did in the last `KEEP_NS`.
    pub fn report(&self, level: log::Level) {
        let counter = (self.counter)();
        for (id, seen) in self.seen.lock().iter().enumerate() {
            let now = seen.track.now();
            let ago = |at: u64| now.saturating_sub(at) as f64 / 1e6;
            let (what, detail, since) = seen.track.doing();
            log::log!(
                level,
                "vcpu {id}: at counter {counter} it does {} {detail:#x} for {:.1} ms",
                what.name(),
                ago(since)
            );
            for part in seen.parts() {
                // A part in which it ran, or was not to run, says nothing.
                if part.ran.saturating_sub(part.kernel) + part.waited < part.long * 3 / 4 {
                    log::log!(
                        level,
                        "vcpu {id}: {:.0} ms ago, {}",
                        ago(part.from),
                        part.line()
                    );
                }
            }
            for stay in seen.track.long(now.saturating_sub(KEEP_NS)) {
                // A long `WFE` can be a wake that this program lost.
                if !matches!(stay.what, What::Halt | What::Parked) {
                    log::log!(
                        level,
                        "vcpu {id}: {:.1} ms ago, {} {:#x} for {:.1} ms",
                        ago(stay.from),
                        stay.what.name(),
                        stay.detail,
                        (stay.to - stay.from) as f64 / 1e6
                    );
                }
            }
        }
        if let Some(track) = self.tracks.first() {
            let now = track.now();
            for blind in &self.own.lock().blind {
                log::log!(
                    level,
                    "the watcher of the vCPUs: {:.0} ms ago, it did not look for {:.0} ms, {:.0} ms of it without a host CPU",
                    now.saturating_sub(blind.from) as f64 / 1e6,
                    blind.long as f64 / 1e6,
                    blind.ready as f64 / 1e6
                );
            }
        }
        let mut slow: Vec<Slow> = Vec::new();
        for one in self.tracks.iter().flat_map(|track| track.slow()) {
            match slow.iter_mut().find(|s| s.page == one.page) {
                Some(s) => {
                    s.count += one.count;
                    s.longest = s.longest.max(one.longest);
                }
                None => slow.push(one),
            }
        }
        slow.sort_by_key(|s| std::cmp::Reverse(s.longest));
        for one in slow.iter().take(SLOW) {
            log::log!(
                level,
                "device accesses of 2 ms or more at {:#x}: {}, the longest {:.1} ms",
                one.page,
                one.count,
                one.longest as f64 / 1e6
            );
        }
        log::log!(
            level,
            "the vCPUs did not run {} times for {} ms",
            self.gaps.load(Ordering::Relaxed),
            GAP_NS / 1_000_000
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thread_that_sleeps_without_the_guest_is_a_gap_and_one_in_wfi_is_none() {
        let sample = |at, ran, ready, halt| {
            let mut spent = [0; What::COUNT];
            spent[What::Halt as usize] = halt;
            Sample {
                at,
                ran,
                ready,
                spent,
                ..Sample::default()
            }
        };
        let start = sample(1_000_000, 5, 7, 0);
        let ends = 1_000_000 + GAP_NS;
        let slept = Period::between(&start, &sample(ends, 5, 7, 0));
        assert!(slept.is_gap());
        assert_eq!(slept.slept(), GAP_NS);
        let ready = Period::between(&start, &sample(ends, 5, 7 + GAP_NS, 0));
        assert!(ready.is_gap());
        assert_eq!(ready.slept(), 0);
        assert!(!Period::between(&start, &sample(ends, 5, 7, GAP_NS)).is_gap());
        let mut turned = sample(ends, 5 + GAP_NS, 7, 0);
        assert!(!Period::between(&start, &turned).is_gap());
        turned.spent[What::Broadcast as usize] = GAP_NS;
        assert!(Period::between(&start, &turned).is_gap());
        // It uses a host CPU, and the guest gets nothing.
        let mut kernel = sample(ends, 5 + GAP_NS, 7, 0);
        kernel.kernel = GAP_NS;
        assert!(Period::between(&start, &kernel).is_gap());
        let mut translates = sample(ends, 5 + GAP_NS, 7, 0);
        translates.stay = GAP_NS;
        assert!(Period::between(&start, &translates).is_gap());
    }

    #[test]
    fn the_watcher_sees_the_thread_of_a_vcpu_stand_and_says_for_what() {
        use vmlab_hv_tcg_aarch64::track;
        let stall = Stall::start(1, || 0);
        let track = stall.track(0);
        std::thread::spawn(move || {
            track::attach(Some(track));
            let _device = track::enter(What::Device, 0x2000);
            std::thread::sleep(Duration::from_millis(400));
        })
        .join()
        .unwrap();
        assert!(stall.gaps.load(Ordering::Relaxed) > 0);
        let stays = track.long(0);
        assert_eq!((stays[0].what, stays[0].detail), (What::Device, 0x2000));
    }

    #[test]
    fn the_watcher_notes_that_it_did_not_look() {
        let mut own = Own::default();
        assert!(own.look(1_000).is_none());
        assert!(own.look(1_000 + GAP_NS - 1).is_none());
        let blind = own.look(1_000 + 3 * GAP_NS).unwrap();
        assert_eq!(blind.long, 2 * GAP_NS + 1);
        assert_eq!(own.blind.len(), 1);
        // A later one drops what is older than a report goes back.
        own.look(2 * KEEP_NS).unwrap();
        assert_eq!(own.blind.len(), 1);
    }

    #[test]
    fn a_vcpu_that_comes_to_no_instruction_gets_a_report_and_eight_are_the_most() {
        let stall = Stall::start(1, || 0);
        for _ in 0..ASKED + 3 {
            stall.track(0).ask();
            stall.look();
        }
        assert!(!stall.track(0).take_asked());
        assert!(stall.asked.load(Ordering::Relaxed) >= ASKED);
    }

    #[test]
    fn the_code_that_sleeps_is_named_by_its_mapping() {
        let maps = "1000-3000 r-xp 00000400 00:01 7   /usr/bin/a tool\n\
                    5000-6000 r-xs 00000000 00:01 8 /memfd:vmlab-hv-jit (deleted)\n\
                    7000-8000 rwxp 00000000 00:00 0 \n";
        let place = |text| code_place(text, maps);
        assert_eq!(place("-1 0x7ffd 0x1010\n").unwrap(), "a at 0x410");
        assert_eq!(
            place("202 0x1 0x2 0x3 0x4 0x5 0x6 0x7ffd 0x5020\n").unwrap(),
            "memfd:vmlab-hv-jit at 0x20"
        );
        assert_eq!(
            place("-1 0x7ffd 0x7000").unwrap(),
            "memory without a name at 0x0"
        );
        assert_eq!(place("-1 0x7ffd 0x9000"), None);
        assert_eq!(place("running\n"), None);
    }

    #[test]
    fn the_two_times_of_the_host_are_read() {
        assert_eq!(schedstat("123 45 6\n"), Some((123, 45)));
        assert_eq!(schedstat(""), None);
        let stat = "7 (vcpu) 0) S 1 2 3 4 5 6 7 8 9 10 11 12 13";
        assert_eq!(faults_and_kernel(stat), Some((9, 120_000_000)));
    }
}
