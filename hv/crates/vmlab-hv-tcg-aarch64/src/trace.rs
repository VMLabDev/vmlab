//! The guest trace (phase macos-m1, card MC6b): the last blocks that a CPU
//! started and the last loads and stores that it made, written out when it
//! takes a chosen exception.
//!
//! A stop that touches no register and no device (a data abort at address
//! 0 inside the kernel, MC6-REPORT.md Q7) is named by where the value came
//! from: which load gave it, from which address, and which store left it
//! there. The trace keeps three rings, of the last `blocks` block start
//! addresses, the last `loads` loads and the last `stores` stores, each with
//! the number of the block it ran in. When the CPU takes a synchronous
//! exception that the trigger matches (its class, its FAR and the PC that
//! took it, each optional), the rings and the general registers become
//! lines of `Trace::reports`, which the owner of the CPU writes to the log
//! of the run. A stop that is no exception (a panic that spins) has the
//! second trigger: a block that starts at a chosen place, or in the `span`
//! bytes before it, writes the same lines. A watched address adds a line
//! for every store that covers it, at the time of the store.
//!
//! Addresses and values are written as `<region>+<offset>` where they fall
//! in a region that the machine names (`Regions`), so that a trace of a
//! kernel with a random slide reads the same in every run. A region of
//! the trigger and of a watch is resolved when it is used, so the machine
//! may name its regions after the CPU was made, and again at each boot.
//!
//! The trace records the addresses and the loaded and stored values of the
//! running guest, not its instructions: nothing decodes or prints a word of
//! the guest's code (phase macos-m1 MD2, MD3).
//!
//! The CPU keeps its accesses while the trace is on (the log of accesses,
//! with compiled code on `jit::Memory::Logged`), and it runs one block per
//! dispatch: no chaining, no jump cache served from the thunk, no last
//! instruction served from the thunk and no superblocks, under the JIT and
//! the interpreter alike (`Cpu::set_trace`). Off, it costs a test of an
//! `Option` per block that the run loop dispatches, and nothing in compiled
//! code.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::{Arc, RwLock};

use crate::exec::Access;
use crate::state::State;

/// A named range of guest addresses, `start` to `end` exclusive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Region {
    pub name: String,
    pub start: u64,
    pub end: u64,
}

/// The regions that the machine names, shared with every CPU's trace.
pub type Regions = Arc<RwLock<Vec<Region>>>;

/// An address of the trigger or of a watch: absolute, or an offset into a
/// named region.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    At(u64),
    In(String, u64),
}

impl Place {
    fn parse(text: &str) -> Result<Self, String> {
        match text.split_once('+') {
            Some((name, offset)) if !name.is_empty() => {
                Ok(Self::In(name.to_string(), number(offset)?))
            }
            _ => Ok(Self::At(number(text)?)),
        }
    }

    /// The address, where its region is known.
    fn resolve(&self, regions: &[Region]) -> Option<u64> {
        match self {
            Self::At(address) => Some(*address),
            Self::In(name, offset) => regions
                .iter()
                .find(|region| &region.name == name)
                .map(|region| region.start.wrapping_add(*offset)),
        }
    }
}

fn number(text: &str) -> Result<u64, String> {
    let text = text.trim();
    let parsed = match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(&hex.replace('_', ""), 16),
        None => text.replace('_', "").parse(),
    };
    parsed.map_err(|_| format!("{text:?} is not a number"))
}

/// What the trace keeps and when it writes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spec {
    /// The length of each ring.
    pub blocks: usize,
    pub loads: usize,
    pub stores: usize,
    /// The trigger: the exception class (ESR bits 31 to 26), FAR, and the
    /// PC of the instruction that took it. An absent part matches any.
    pub class: Option<u8>,
    pub far: Option<Place>,
    /// A bound of FAR in place of its value (card #2723): the exception
    /// matches when its FAR is below this number. For a fault at a low
    /// address that differs from run to run.
    pub far_below: Option<u64>,
    pub pc: Option<Place>,
    /// The second trigger: a block that starts at this place, or at most
    /// `span` bytes before it. With it the exception trigger is off unless
    /// the spec gives one of its parts.
    pub at: Option<Place>,
    pub span: u64,
    /// How many matches write the rings.
    pub count: u32,
    /// Addresses whose stores each give a line.
    pub watch: Vec<Place>,
    /// The third trigger (card #2739): a load that covers this place. It
    /// finds the code that reads a known cell or a known text, where no
    /// code address is known yet.
    pub read: Option<Place>,
    /// With `at` or `read`: the rings are written this many blocks after
    /// the match, so they hold what the guest did after it.
    pub after: u64,
}

impl Default for Spec {
    fn default() -> Self {
        Self {
            blocks: 64,
            loads: 64,
            stores: 32,
            class: None,
            far: None,
            far_below: None,
            pc: None,
            at: None,
            span: 0,
            count: 1,
            watch: Vec::new(),
            read: None,
            after: 0,
        }
    }
}

/// The most lines that the watched addresses give in one run.
pub const WATCH_LINES: u32 = 4096;

impl std::str::FromStr for Spec {
    type Err = String;

    /// `key=value` pairs separated by commas: `blocks`, `loads`, `stores`,
    /// `class`, `far`, `far_below`, `pc`, `at`, `span`, `count`, `read`,
    /// `after` and `watch` (more than once). A place is a number, or
    /// `<region>+<offset>`.
    fn from_str(text: &str) -> Result<Self, String> {
        let mut spec = Self::default();
        for part in text
            .split(',')
            .map(str::trim)
            .filter(|part| !part.is_empty())
        {
            let (key, value) = part
                .split_once('=')
                .ok_or_else(|| format!("{part:?} is not key=value"))?;
            let size = |value: &str| -> Result<usize, String> {
                usize::try_from(number(value)?).map_err(|_| format!("{value:?} is too large"))
            };
            match key.trim() {
                "blocks" => spec.blocks = size(value)?,
                "loads" => spec.loads = size(value)?,
                "stores" => spec.stores = size(value)?,
                "class" => {
                    let class = number(value)?;
                    spec.class = Some(
                        u8::try_from(class)
                            .ok()
                            .filter(|class| *class < 0x40)
                            .ok_or_else(|| format!("the class {value:?} is not below 0x40"))?,
                    );
                }
                "far" => spec.far = Some(Place::parse(value)?),
                "far_below" => spec.far_below = Some(number(value)?),
                "pc" => spec.pc = Some(Place::parse(value)?),
                "at" => spec.at = Some(Place::parse(value)?),
                "span" => spec.span = number(value)?,
                "count" => {
                    spec.count = u32::try_from(number(value)?)
                        .map_err(|_| format!("the count {value:?} is too large"))?;
                }
                "watch" => spec.watch.push(Place::parse(value)?),
                "read" => spec.read = Some(Place::parse(value)?),
                "after" => spec.after = number(value)?,
                other => return Err(format!("the trace has no key {other:?}")),
            }
        }
        Ok(spec)
    }
}

/// One access in a ring, with the number of the block that made it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kept {
    pub block: u64,
    pub access: Access,
}

/// The rings of one CPU.
#[derive(Debug)]
pub struct Trace {
    spec: Spec,
    regions: Regions,
    /// The block number and the start address of each block.
    blocks: VecDeque<(u64, u64)>,
    loads: VecDeque<Kept>,
    stores: VecDeque<Kept>,
    /// The number of the block that runs now: 1 for the first.
    block: u64,
    /// Its start address.
    at: u64,
    written: u32,
    watch_lines: u32,
    /// A match of `at` or `read` whose rings are not written yet: its
    /// head and the blocks that still have to start before they are.
    pending: Option<(String, u64)>,
    /// The lines that the owner of the CPU writes to its log, in order.
    pub reports: Vec<String>,
}

fn push<T>(ring: &mut VecDeque<T>, length: usize, item: T) {
    if length == 0 {
        return;
    }
    if ring.len() == length {
        ring.pop_front();
    }
    ring.push_back(item);
}

impl Trace {
    pub fn new(spec: Spec, regions: Regions) -> Self {
        Self {
            blocks: VecDeque::with_capacity(spec.blocks),
            loads: VecDeque::with_capacity(spec.loads),
            stores: VecDeque::with_capacity(spec.stores),
            spec,
            regions,
            block: 0,
            at: 0,
            written: 0,
            watch_lines: 0,
            pending: None,
            reports: Vec::new(),
        }
    }

    pub fn spec(&self) -> &Spec {
        &self.spec
    }

    /// The block start addresses in the ring, oldest first.
    pub fn blocks(&self) -> impl Iterator<Item = u64> + '_ {
        self.blocks.iter().map(|(_, at)| *at)
    }

    pub fn loads(&self) -> impl Iterator<Item = &Kept> {
        self.loads.iter()
    }

    pub fn stores(&self) -> impl Iterator<Item = &Kept> {
        self.stores.iter()
    }

    /// The lines written since the last call.
    pub fn take_reports(&mut self) -> Vec<String> {
        std::mem::take(&mut self.reports)
    }

    fn regions(&self) -> Vec<Region> {
        self.regions
            .read()
            .map(|regions| regions.clone())
            .unwrap_or_default()
    }

    /// `address` as `<region>+<offset>` where a region holds it.
    pub fn name(&self, address: u64) -> String {
        name_in(&self.regions(), address)
    }

    /// A block starts at `pc`, with the CPU in `state`. The accesses that
    /// `log` holds belong to the block before it. Where the block trigger
    /// matches, the rings become lines of `reports`.
    pub(crate) fn block(&mut self, pc: u64, state: &State, log: Option<&mut Vec<Access>>) {
        self.drain(log);
        self.block += 1;
        self.at = pc;
        push(&mut self.blocks, self.spec.blocks, (self.block, pc));
        if let Some((head, left)) = self.pending.take() {
            if left > 1 {
                self.pending = Some((head, left - 1));
            } else {
                let regions = self.regions();
                let head = format!(
                    "{head}, written before block #{} at {}",
                    self.block,
                    name_in(&regions, pc),
                );
                self.write(head, &regions, state);
            }
            return;
        }
        if self.written >= self.spec.count {
            return;
        }
        let Some(place) = &self.spec.at else {
            return;
        };
        let regions = self.regions();
        let Some(place) = place.resolve(&regions) else {
            return;
        };
        if place.wrapping_sub(pc) > self.spec.span {
            return;
        }
        self.written += 1;
        let head = format!(
            "trace {} of {}: block #{} starts at {} at EL{}",
            self.written,
            self.spec.count,
            self.block,
            name_in(&regions, pc),
            state.context.el,
        );
        if self.spec.after > 0 {
            self.pending = Some((head, self.spec.after));
        } else {
            self.write(head, &regions, state);
        }
    }

    /// A load of the block that just ended covers the place of `read`: the
    /// match is kept, and the next block that starts writes the rings, or
    /// the block `after` blocks later.
    fn read_matches(&mut self, regions: &[Region], access: &Access) {
        self.written += 1;
        let head = format!(
            "trace {} of {}: block #{} at {} loads {} bytes at {}",
            self.written,
            self.spec.count,
            self.block,
            name_in(regions, self.at),
            access.bytes,
            name_in(regions, access.address),
        );
        self.pending = Some((head, self.spec.after.max(1)));
    }

    /// Whether the spec has the exception trigger: a part of it, or no
    /// block trigger.
    fn on_exceptions(&self) -> bool {
        self.spec.class.is_some()
            || self.spec.far.is_some()
            || self.spec.far_below.is_some()
            || self.spec.pc.is_some()
            || (self.spec.at.is_none() && self.spec.read.is_none())
    }

    /// Move the accesses of `log` into the rings.
    pub(crate) fn drain(&mut self, log: Option<&mut Vec<Access>>) {
        let Some(log) = log else {
            return;
        };
        if log.is_empty() {
            return;
        }
        let regions = if self.spec.watch.is_empty() && self.spec.read.is_none() {
            Vec::new()
        } else {
            self.regions()
        };
        let read = self
            .spec
            .read
            .as_ref()
            .and_then(|place| place.resolve(&regions));
        let watched: Vec<u64> = self
            .spec
            .watch
            .iter()
            .filter_map(|place| place.resolve(&regions))
            .collect();
        for access in log.drain(..) {
            let kept = Kept {
                block: self.block,
                access,
            };
            if access.write {
                if watched
                    .iter()
                    .any(|&address| address.wrapping_sub(access.address) < u64::from(access.bytes))
                    && self.watch_lines < WATCH_LINES
                {
                    self.watch_lines += 1;
                    self.reports.push(format!(
                        "watch: block #{} at {} stores {} bytes {} at {}",
                        self.block,
                        name_in(&regions, self.at),
                        access.bytes,
                        value_in(&regions, access.value),
                        name_in(&regions, access.address),
                    ));
                }
                push(&mut self.stores, self.spec.stores, kept);
            } else {
                push(&mut self.loads, self.spec.loads, kept);
                if read.is_some_and(|address| {
                    address.wrapping_sub(access.address) < u64::from(access.bytes)
                }) && self.pending.is_none()
                    && self.written < self.spec.count
                {
                    self.read_matches(&regions, &access);
                }
            }
        }
    }

    /// The CPU took a synchronous exception at `pc` with the syndrome
    /// `esr` and the FAR `far`, from the level `from` to `to`; `state` is
    /// the state after the entry. Where the trigger matches, the rings
    /// become lines of `reports`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn taken(
        &mut self,
        esr: u32,
        far: Option<u64>,
        pc: u64,
        (from, to): (u8, u8),
        state: &State,
        log: Option<&mut Vec<Access>>,
    ) {
        self.drain(log);
        if self.written >= self.spec.count || !self.on_exceptions() {
            return;
        }
        let class = (esr >> 26) as u8;
        let regions = self.regions();
        let matches = |place: &Option<Place>, value: Option<u64>| match place {
            None => true,
            Some(place) => value.is_some() && place.resolve(&regions) == value,
        };
        if self.spec.class.is_some_and(|wanted| wanted != class)
            || !matches(&self.spec.far, far)
            || self
                .spec
                .far_below
                .is_some_and(|bound| far.is_none_or(|far| far >= bound))
            || !matches(&self.spec.pc, Some(pc))
        {
            return;
        }
        self.written += 1;
        let name = |address| name_in(&regions, address);
        let head = format!(
            "trace {} of {}: exception class {class:#04x} (ESR {esr:#010x}) at {} from EL{from} to EL{to}, FAR {}, in block #{} at {}",
            self.written,
            self.spec.count,
            name(pc),
            far.map_or("none".to_string(), name),
            self.block,
            name(self.at),
        );
        self.write(head, &regions, state);
    }

    /// The lines of one match: `head`, the general registers of `state`
    /// and the rings.
    fn write(&mut self, head: String, regions: &[Region], state: &State) {
        let name = |address| name_in(regions, address);
        let mut lines = vec![head];
        for row in 0..8 {
            let mut line = String::from("registers:");
            for n in (row * 4)..(row * 4 + 4).min(31) {
                let _ = write!(line, " x{n} {}", value_in(regions, u128::from(state.x(n))));
            }
            lines.push(line);
        }
        lines.push(format!(
            "the last {} blocks, oldest first",
            self.blocks.len()
        ));
        for (block, at) in &self.blocks {
            lines.push(format!("block #{block} at {}", name(*at)));
        }
        for (what, ring) in [("loads", &self.loads), ("stores", &self.stores)] {
            lines.push(format!("the last {} {what}, oldest first", ring.len()));
            for kept in ring {
                lines.push(format!(
                    "{} block #{} [{}] {} bytes {}",
                    &what[..what.len() - 1],
                    kept.block,
                    name(kept.access.address),
                    kept.access.bytes,
                    value_in(regions, kept.access.value),
                ));
            }
        }
        lines.push("end of the trace".to_string());
        self.reports.extend(lines);
    }
}

fn name_in(regions: &[Region], address: u64) -> String {
    match regions
        .iter()
        .find(|region| (region.start..region.end).contains(&address))
    {
        Some(region) => format!("{}+{:#x}", region.name, address - region.start),
        None => format!("{address:#x}"),
    }
}

/// A value, with its place in a region where it is an address in one.
fn value_in(regions: &[Region], value: u128) -> String {
    let named = u64::try_from(value)
        .ok()
        .filter(|address| {
            regions
                .iter()
                .any(|region| (region.start..region.end).contains(address))
        })
        .map(|address| name_in(regions, address));
    match named {
        Some(named) => format!("{value:#x} ({named})"),
        None => format!("{value:#x}"),
    }
}

#[cfg(test)]
mod tests;
