//! What the render thread's time in one pass goes into (card #3729). The line
//! of a frame gives the pass as one number, and in the starts of macOS 27.3.1
//! two thirds of it were work of the processor with no name. The parts follow
//! one another, so each moment of a pass is in one of them. The calls for
//! memory are counted beside them, within the part that made them.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::time::{Duration, Instant};

/// A part of a pass, in their order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// The targets as guest memory holds them.
    Targets,
    /// The address table and the background program's uniforms.
    Table,
    /// The uniforms, the indices and the probe sets of the draws.
    Buffers,
    /// The images of the textures, and their bytes for the upload.
    Textures,
    /// The attachments and the other images of the pass.
    Images,
    Pipelines,
    Descriptors,
    /// The command buffer.
    Record,
    /// From the submission to the end of the device's work.
    Wait,
    /// The probe sets and the queries read.
    ReadBack,
    /// What the pass made, given back.
    Free,
    /// The targets into guest memory.
    Store,
}

const NAMES: [&str; 12] = [
    "targets",
    "table",
    "buffers",
    "textures",
    "images",
    "pipelines",
    "descriptors",
    "record",
    "wait",
    "read-back",
    "free",
    "store",
];

/// Calls of one kind: how many, their bytes and their time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Calls {
    pub n: u64,
    pub bytes: u64,
    pub time: Duration,
}

impl Calls {
    fn add(&mut self, bytes: u64, time: Duration) {
        self.n += 1;
        self.bytes += bytes;
        self.time += time;
    }
}

/// The parts of the pass that runs, or of the last one.
#[derive(Debug)]
pub struct Costs {
    last: Cell<Instant>,
    parts: RefCell<[Duration; NAMES.len()]>,
    /// Memory asked of the driver, given back to it, and buffers of an earlier
    /// job filled with zeros.
    pub made: Cell<Calls>,
    pub freed: Cell<Calls>,
    pub cleared: Cell<Calls>,
}

impl Default for Costs {
    fn default() -> Self {
        Self {
            last: Cell::new(Instant::now()),
            parts: RefCell::default(),
            made: Cell::default(),
            freed: Cell::default(),
            cleared: Cell::default(),
        }
    }
}

impl Costs {
    /// A pass begins.
    pub fn begin(&self) {
        *self.parts.borrow_mut() = Default::default();
        for calls in [&self.made, &self.freed, &self.cleared] {
            calls.set(Calls::default());
        }
        self.last.set(Instant::now());
    }

    /// The time since the end of the part before was `part`.
    pub fn end_of(&self, part: Part) {
        let now = Instant::now();
        self.parts.borrow_mut()[part as usize] += now - self.last.replace(now);
    }

    /// Run `call`, one of `calls` for `bytes` bytes.
    pub fn count<R>(calls: &Cell<Calls>, bytes: u64, call: impl FnOnce() -> R) -> R {
        let from = Instant::now();
        let result = call();
        let mut sum = calls.get();
        sum.add(bytes, from.elapsed());
        calls.set(sum);
        result
    }

    /// The time of `part`.
    #[cfg(test)]
    pub fn of(&self, part: Part) -> Duration {
        self.parts.borrow()[part as usize]
    }
}

impl fmt::Display for Costs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (name, time) in NAMES.iter().zip(self.parts.borrow().iter()) {
            write!(f, "{name} {} us, ", time.as_micros())?;
        }
        for (i, (name, calls)) in [
            ("new", &self.made),
            ("freed", &self.freed),
            ("cleared", &self.cleared),
        ]
        .into_iter()
        .enumerate()
        {
            let Calls { n, bytes, time } = calls.get();
            let comma = if i == 0 { "" } else { ", " };
            let (kib, us) = (bytes / 1024, time.as_micros());
            write!(f, "{comma}{name} {n} of {kib} KiB in {us} us")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_moment_of_a_pass_is_in_one_part() {
        let costs = Costs::default();
        costs.begin();
        let from = Instant::now();
        std::thread::sleep(Duration::from_millis(3));
        costs.end_of(Part::Targets);
        Costs::count(&costs.made, 4096, || {
            std::thread::sleep(Duration::from_millis(2))
        });
        costs.end_of(Part::Buffers);
        costs.end_of(Part::Store);
        let whole = from.elapsed();
        assert!(costs.of(Part::Targets) >= Duration::from_millis(3));
        assert!(costs.of(Part::Buffers) >= costs.made.get().time);
        let sum: Duration = costs.parts.borrow().iter().sum();
        assert!(sum <= whole + Duration::from_millis(1), "{sum:?} {whole:?}");
        assert_eq!((costs.made.get().n, costs.made.get().bytes), (1, 4096));
        let line = costs.to_string();
        assert!(line.starts_with("targets "), "{line}");
        assert!(line.contains(" us, new 1 of 4 KiB in "), "{line}");
        costs.begin();
        assert_eq!(costs.made.get(), Calls::default());
        assert_eq!(costs.of(Part::Targets), Duration::ZERO);
    }
}
