//! What each vCPU does on the host when it does not run guest code (macos-m1
//! card #3655): the reason, since when, and the time that each reason took.
//!
//! A guest whose CPU holds a lock gives up when that CPU stands still for
//! about a tenth of a second. The places of this program where a vCPU can
//! stand say so here, with a clock read on the way in and on the way out. The
//! watcher of the machine (`vmlab-hv-vmm`, `vcpu/stall.rs`) reads it together
//! with what the host says of the thread.
//!
//! The thread of a vCPU names its `Track` with [`attach`]. On a thread
//! without one, [`enter`] does nothing.

use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

/// What a vCPU does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum What {
    /// The loop around the guest code, and what has no reason of its own. Its
    /// time is the time in no other reason.
    Loop,
    /// Guest code, with the walks of the page tables and the faults of the
    /// host pages below it.
    Guest,
    /// It translates and compiles a block.
    Translate,
    /// It waits until the other vCPUs took an invalidation or code mail.
    Broadcast,
    /// It waits for the vCPU that compiles the block it wants.
    Claim,
    /// It drops the oldest part of the shared code, or frees one.
    Cut,
    /// It waits for a free part of the shared code, or until it is emptied.
    Part,
    /// It asks for the barrier of new code.
    Barrier,
    /// A device access. The detail is its address.
    Device,
    /// `WFI`.
    Halt,
    /// `WFE`. The detail is 1 with an exclusive mark.
    Event,
    /// It is off, or the machine does not run: a pause, the guest's sleep, a
    /// snapshot, a reset.
    Parked,
}

impl What {
    pub const COUNT: usize = 12;
    pub const ALL: [Self; Self::COUNT] = [
        Self::Loop,
        Self::Guest,
        Self::Translate,
        Self::Broadcast,
        Self::Claim,
        Self::Cut,
        Self::Part,
        Self::Barrier,
        Self::Device,
        Self::Halt,
        Self::Event,
        Self::Parked,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Loop => "loop",
            Self::Guest => "guest",
            Self::Translate => "translate",
            Self::Broadcast => "broadcast",
            Self::Claim => "claim",
            Self::Cut => "cut",
            Self::Part => "part",
            Self::Barrier => "barrier",
            Self::Device => "device",
            Self::Halt => "wfi",
            Self::Event => "wfe",
            Self::Parked => "parked",
        }
    }

    /// The CPU is not to run: no gap.
    pub fn waits(self) -> bool {
        matches!(self, Self::Halt | Self::Event | Self::Parked)
    }
}

/// A reason that lasted at least this long is kept with its time.
pub const LONG_NS: u64 = 2_000_000;
/// The long reasons that a track keeps.
const KEPT: usize = 512;

/// One long stay outside guest code, in the time of [`Track::now`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stay {
    pub what: What,
    pub detail: u64,
    pub from: u64,
    pub to: u64,
}

/// The long device accesses to one page of addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slow {
    /// The first address of the page.
    pub page: u64,
    /// How many took `LONG_NS` or more, and the longest one.
    pub count: u64,
    pub longest: u64,
}

/// What the vCPU did before a stay: the reason, its detail and its time, and
/// the time at which the stay began.
type Before = (What, u64, u64, u64);

/// The record of one vCPU.
#[derive(Debug)]
pub struct Track {
    origin: Instant,
    /// The thread, or 0 before it runs.
    thread: AtomicU64,
    what: AtomicUsize,
    detail: AtomicU64,
    since: AtomicU64,
    /// The time in each reason, without the reason that it is in now. A
    /// reason inside another is counted in both.
    spent: [AtomicU64; What::COUNT],
    long: Mutex<VecDeque<Stay>>,
    /// One for each page of device registers with a long access.
    slow: Mutex<Vec<Slow>>,
    /// The vCPU asks for a report (`Track::ask`).
    asked: AtomicBool,
}

impl Track {
    /// A track whose time counts from `origin`, one for all vCPUs.
    ///
    /// It lives as long as the process: a machine has a few of them, and its
    /// threads and the watcher read them without a count of owners.
    pub fn new(origin: Instant) -> &'static Self {
        Box::leak(Box::new(Self {
            origin,
            thread: AtomicU64::new(0),
            what: AtomicUsize::new(0),
            detail: AtomicU64::new(0),
            since: AtomicU64::new(0),
            spent: Default::default(),
            long: Mutex::default(),
            slow: Mutex::default(),
            asked: AtomicBool::new(false),
        }))
    }

    /// Nanoseconds since the origin.
    pub fn now(&self) -> u64 {
        self.origin.elapsed().as_nanos() as u64
    }

    /// The thread of the vCPU, once it ran.
    pub fn thread(&self) -> Option<u64> {
        Some(self.thread.load(Ordering::Relaxed)).filter(|id| *id != 0)
    }

    /// What the vCPU does now, its detail, and since when. The three can be
    /// of two reasons when it changes meanwhile.
    pub fn doing(&self) -> (What, u64, u64) {
        (
            What::ALL[self.what.load(Ordering::Relaxed) % What::COUNT],
            self.detail.load(Ordering::Relaxed),
            self.since.load(Ordering::Relaxed),
        )
    }

    /// The nanoseconds in `what` until now, the stay that goes on without.
    pub fn spent(&self, what: What) -> u64 {
        self.spent[what as usize].load(Ordering::Relaxed)
    }

    /// The long stays that ended after `after`.
    pub fn long(&self, after: u64) -> Vec<Stay> {
        let long = self.long.lock().unwrap_or_else(|e| e.into_inner());
        long.iter()
            .filter(|stay| stay.to > after)
            .copied()
            .collect()
    }

    /// The device pages with long accesses since the start, without an order.
    pub fn slow(&self) -> Vec<Slow> {
        self.slow.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The guest did what it does when it panics: the watcher is to write
    /// its report now, and not when the machine resets.
    pub fn ask(&self) {
        self.asked.store(true, Ordering::Relaxed);
    }

    /// Whether [`Track::ask`] came since the last call.
    pub fn take_asked(&self) -> bool {
        self.asked.load(Ordering::Relaxed) && self.asked.swap(false, Ordering::Relaxed)
    }

    fn set(&self, what: What, detail: u64, since: u64) {
        self.what.store(what as usize, Ordering::Relaxed);
        self.detail.store(detail, Ordering::Relaxed);
        self.since.store(since, Ordering::Relaxed);
    }

    /// Only the thread of the vCPU writes.
    fn add(&self, what: What, time: u64) {
        let spent = &self.spent[what as usize];
        spent.store(spent.load(Ordering::Relaxed) + time, Ordering::Relaxed);
    }

    fn begin(&self, what: What, detail: u64) -> Before {
        let (old, old_detail, old_since) = self.doing();
        let now = self.now();
        if old == What::Loop {
            self.add(What::Loop, now - old_since);
        }
        self.set(what, detail, now);
        (old, old_detail, old_since, now)
    }

    fn end(&self, what: What, detail: u64, (old, old_detail, old_since, from): Before) {
        let to = self.now();
        self.add(what, to - from);
        // The loop begins again: it has the time outside every reason.
        let since = if old == What::Loop { to } else { old_since };
        self.set(old, old_detail, since);
        if to - from >= LONG_NS && what == What::Device {
            let page = detail & !0x3fff;
            let mut slow = self.slow.lock().unwrap_or_else(|e| e.into_inner());
            let at = slow.iter().position(|s| s.page == page).unwrap_or_else(|| {
                slow.push(Slow {
                    page,
                    count: 0,
                    longest: 0,
                });
                slow.len() - 1
            });
            slow[at].count += 1;
            slow[at].longest = slow[at].longest.max(to - from);
        }
        if to - from >= LONG_NS && what != What::Guest {
            let mut long = self.long.lock().unwrap_or_else(|e| e.into_inner());
            if long.len() == KEPT {
                long.pop_front();
            }
            long.push_back(Stay {
                what,
                detail,
                from,
                to,
            });
        }
    }
}

thread_local! {
    static TRACK: Cell<Option<&'static Track>> = const { Cell::new(None) };
}

/// The calling thread runs the vCPU of `track` from now on, or none.
pub fn attach(track: Option<&'static Track>) {
    if let Some(track) = track
        && track.thread().is_none()
    {
        // `/proc/thread-self` names the thread without a call of libc.
        let id = std::fs::read_link("/proc/thread-self")
            .ok()
            .and_then(|path| path.file_name()?.to_str()?.parse().ok());
        track.set(What::Loop, 0, track.now());
        track.thread.store(id.unwrap_or(0), Ordering::Relaxed);
    }
    TRACK.set(track);
}

/// The vCPU of this thread does `what` until the guard goes.
#[inline]
pub fn enter(what: What, detail: u64) -> Stands {
    Stands {
        what,
        detail,
        before: TRACK.get().map(|track| (track, track.begin(what, detail))),
    }
}

/// The guard of [`enter`].
pub struct Stands {
    what: What,
    detail: u64,
    before: Option<(&'static Track, Before)>,
}

impl Drop for Stands {
    #[inline]
    fn drop(&mut self) {
        if let Some((track, before)) = self.before {
            track.end(self.what, self.detail, before);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_reason_inside_another_goes_back_to_it_and_a_long_one_is_kept() {
        let track = Track::new(Instant::now());
        {
            let _none = enter(What::Cut, 1);
        }
        assert_eq!(track.spent(What::Cut), 0, "no track on this thread yet");
        // Each clock here starts before the loop's time and stops after it, so
        // that the loop never has more, however long the host stops the thread.
        let outside = Instant::now();
        attach(Some(track));
        assert!(track.thread().is_some());
        let guest = enter(What::Guest, 0);
        let outside = outside.elapsed().as_nanos() as u64;
        {
            let _device = enter(What::Device, 0x1000);
            assert_eq!(track.doing().0, What::Device);
            assert_eq!(track.doing().1, 0x1000);
            std::thread::sleep(Duration::from_millis(3));
        }
        assert_eq!(track.doing().0, What::Guest);
        // The loop has the time between two reasons, and not that in one. It
        // begins again inside of the drop.
        let slept = Instant::now();
        drop(guest);
        assert_eq!(track.doing().0, What::Loop);
        let before = track.spent(What::Loop);
        assert!(before <= outside, "{before} of {outside}");
        std::thread::sleep(Duration::from_millis(3));
        drop(enter(What::Guest, 0));
        let slept = slept.elapsed().as_nanos() as u64;
        let grew = track.spent(What::Loop) - before;
        assert!((LONG_NS..=slept).contains(&grew), "{grew} of {slept}");
        let long = track.long(0);
        assert_eq!(long.len(), 1, "{long:?}");
        assert_eq!((long[0].what, long[0].detail), (What::Device, 0x1000));
        assert!(track.spent(What::Device) >= LONG_NS);
        assert!(track.spent(What::Guest) >= track.spent(What::Device));
        assert!(track.long(track.now()).is_empty());
        let slow = track.slow();
        assert_eq!((slow.len(), slow[0].page, slow[0].count), (1, 0, 1));
        assert!(slow[0].longest >= LONG_NS);
        assert!(!track.take_asked());
        track.ask();
        assert!(track.take_asked() && !track.take_asked());
        attach(None);
        let _none = enter(What::Cut, 1);
        assert_eq!(track.doing().0, What::Loop);
    }
}
