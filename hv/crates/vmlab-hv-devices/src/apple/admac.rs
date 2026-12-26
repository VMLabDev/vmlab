//! The audio DMA engine of the Apple M1 (phase macos-m1, card #3283, step
//! B1 of `hv/docs/plans/phase-macos-m1/SOUND.md`): the ADMAC of the node
//! `admac-sio`, at `0x2_3820_0000` on the T8103, behind stream 2 of
//! `dart-sio`, on AIC line 626. No machine of vmlab has it yet: step B3
//! places it.
//!
//! Sources, read for facts, nothing copied: Linux's `apple-admac.c` and the
//! node `dma-controller@238200000` of `t8103.dtsi` (Asahi Linux), m1n1's
//! `proxyclient/m1n1/hw/admac.py`.
//!
//! What the sources say:
//!
//! - 24 channels: an even one plays (TX), an odd one records (RX). A bit of
//!   `TX_EN` or `RX_EN` is a pair of channels. A write of 1 to the enable
//!   register starts, to the clear register next to it stops.
//! - A descriptor is four words into the write port of the channel: the
//!   address, low and high, the length in bytes, and the flags. A report is
//!   four words from its read port: the time, low and high, a word with no
//!   known meaning, and the flags with the ID of the descriptor. Each
//!   channel has a ring of [`SLOTS`] descriptors and one of as many reports.
//! - `RESIDUE` is what is left of the descriptor that plays, in bytes.
//! - The engine has four interrupt outputs with a status and a mask for each
//!   channel. The T8103 wires the output [`OUTPUT`].
//! - The counter runs at 24 MHz and its top bit is always set.
//!
//! *Measured* on the 13.5 kernel (card #3283): before the first sound its
//! driver clears bit 0 of [`CONTROL`] and sets the field in the bits 4 to 6
//! to 0. Then it compares the counter with the time of the kernel.
//!
//! What the model decides, because no source says it:
//!
//! - With bit 0 of [`CONTROL`] clear the counter, and the time in a report,
//!   run [`FAST`] times as fast. The driver takes the rate from what it
//!   measures.
//! - A descriptor leaves its ring when it is done, not when it starts.
//! - The channel goes on when the ring of reports is full. The report is
//!   lost and counted, and the ring has its error.
//! - A descriptor of no bytes is done at once.
//! - `REPEAT` plays the one descriptor again until the rings are reset. That
//!   the real engine then repeats all later ones too is not modelled.
//! - [`SRAM_SIZE`] is room for more than the 2 KiB for each channel that
//!   Linux takes.
//!
//! The clock (`SOUND.md` section 3, D1 and D2): the position of a channel is
//! computed from the machine's counter and the rate of the channel. Nothing
//! counts frames, so a late [`Admac::poll`] moves no report: the time in a
//! report is the computed end of its descriptor. The engine knows no sample
//! rate: the I2S block behind the channel gives it ([`Admac::set_rate`]).
//!
//! The engine reads no sound by itself. Who plays the channel takes the
//! bytes from guest memory with [`Admac::read_sound`], at a position that has
//! passed. A record channel writes silence.

use std::collections::VecDeque;
use std::sync::Arc;

use super::aes::{DmaRead, DmaWrite};
use super::wdt::Counter;
use crate::{BusDevice, DeviceError, IrqLine, Resettable, Snapshot};

/// The size of the register block (`reg` of the Linux node).
pub const SIZE: u64 = 0x3_4000;
/// The channels, playing and recording.
pub const CHANNELS: usize = 24;
/// The descriptors, and the reports, that a channel holds.
pub const SLOTS: usize = 4;
/// The interrupt outputs, and the one that the T8103 wires to the AIC.
pub const OUTPUTS: usize = 4;
pub const OUTPUT: usize = 1;
/// The rate of the counter.
pub const FREQUENCY: u64 = 24_000_000;
/// The rate of a channel until the block behind it says another, in
/// thousandths of a frame a second.
pub const DEFAULT_RATE: u64 = 48_000_000;

pub const TX_EN: u64 = 0x00;
pub const TX_EN_CLR: u64 = 0x04;
pub const RX_EN: u64 = 0x08;
pub const RX_EN_CLR: u64 = 0x0c;
/// The control of the counter. It has no public name. Only bit 0 has a
/// meaning here, the rest is kept as written.
pub const CONTROL: u64 = 0x10;
/// The counter runs at 24 MHz, as at power-on.
pub const CONTROL_REFERENCE: u32 = 1 << 0;
/// The counts of the fast counter in one of the 24 MHz counter.
pub const FAST: u64 = 64;
/// The pairs of channels that raise each output.
pub const TX_INTSTATE: u64 = 0x30;
pub const RX_INTSTATE: u64 = 0x40;
pub const COUNTER_LOW: u64 = 0x70;
pub const COUNTER_HIGH: u64 = 0x74;
pub const TX_SRAM_SIZE: u64 = 0x94;
pub const RX_SRAM_SIZE: u64 = 0x98;
pub const SRAM_SIZE: u32 = 0x8000;

/// The registers of a channel, [`CHANNEL_STRIDE`] apart.
pub const CHANNEL: u64 = 0x8000;
pub const CHANNEL_STRIDE: u64 = 0x200;
pub const CHANNEL_CONTROL: u64 = 0x00;
pub const STATUS: u64 = 0x10;
pub const MASK: u64 = 0x20;
pub const BUS_WIDTH: u64 = 0x40;
pub const SRAM_CARVEOUT: u64 = 0x50;
pub const FIFO_CONTROL: u64 = 0x54;
pub const RESIDUE: u64 = 0x64;
pub const DESCRIPTOR_RING: u64 = 0x70;
pub const REPORT_RING: u64 = 0x74;

/// The ports, 4 bytes for each pair of channels.
pub const TX_DESCRIPTOR: u64 = 0x1_0000;
pub const TX_REPORT: u64 = 0x1_0100;
pub const RX_DESCRIPTOR: u64 = 0x1_4000;
pub const RX_REPORT: u64 = 0x1_4100;

pub const CONTROL_RESET_RINGS: u32 = 1 << 0;
pub const CONTROL_CLEAR_COUNTS: u32 = 1 << 1;

pub const STATUS_DONE: u32 = 1 << 0;
pub const STATUS_DESCRIPTORS_EMPTY: u32 = 1 << 4;
pub const STATUS_REPORTS_FULL: u32 = 1 << 5;
/// High while a ring of the channel has its error.
pub const STATUS_RING_ERROR: u32 = 1 << 6;

pub const RING_EMPTY: u32 = 1 << 8;
pub const RING_FULL: u32 = 1 << 9;
pub const RING_ERROR: u32 = 1 << 10;
pub const RING_READ_SHIFT: u32 = 4;
pub const RING_WORD_SHIFT: u32 = 12;
pub const RING_COUNT_SHIFT: u32 = 16;

pub const FLAG_ID: u32 = 0xff;
pub const FLAG_NOTIFY: u32 = 1 << 16;
pub const FLAG_REPEAT: u32 = 1 << 17;

/// The top bit of the counter.
const COUNTER_TOP: u64 = 1 << 63;
/// The pages of the DART, and so the pieces of a read that can miss.
const PAGE: u64 = 0x4000;
/// How far behind the position [`Admac::read_sound`] still finds the sound:
/// 680 ms of two channels of 32 bits at 48 kHz.
const KEPT_BYTES: u64 = 1 << 18;
const KEPT_DESCRIPTORS: usize = 4096;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Descriptor {
    address: u64,
    length: u32,
    flags: u32,
}

/// Where the sound of a stretch of the channel is.
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
struct Played {
    /// The position of its first byte.
    from: u64,
    address: u64,
    length: u64,
}

/// The slots, the error and the count of a ring.
#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
struct Ring {
    read: u8,
    write: u8,
    error: bool,
    count: u16,
}

impl Ring {
    fn put(&mut self) {
        self.write = (self.write + 1) % SLOTS as u8;
    }

    fn take(&mut self) {
        self.read = (self.read + 1) % SLOTS as u8;
    }

    fn fail(&mut self) {
        self.error = true;
        self.count = self.count.saturating_add(1);
    }

    fn register(&self, level: usize, word: usize) -> u32 {
        let mut value = u32::from(self.write)
            | u32::from(self.read) << RING_READ_SHIFT
            | (word as u32) << RING_WORD_SHIFT
            | u32::from(self.count) << RING_COUNT_SHIFT;
        if level == 0 {
            value |= RING_EMPTY;
        }
        if level == SLOTS {
            value |= RING_FULL;
        }
        if self.error {
            value |= RING_ERROR;
        }
        value
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Channel {
    running: bool,
    /// No descriptor is there to play: the position stands still.
    dry: bool,
    /// The position was `anchor` at the count `since`, and moves by `rate`.
    since: u64,
    anchor: u64,
    rate: u64,
    /// The bytes that have passed since the reset of the machine.
    position: u64,
    /// The bytes that have passed of the first descriptor.
    done: u32,
    descriptors: VecDeque<Descriptor>,
    descriptor_ring: Ring,
    /// The words of a descriptor that is not complete.
    words: Vec<u32>,
    reports: VecDeque<[u32; 4]>,
    report_ring: Ring,
    report_word: usize,
    control: u32,
    status: [u32; OUTPUTS],
    mask: [u32; OUTPUTS],
    bus_width: u32,
    sram_carveout: u32,
    fifo_control: u32,
    played: VecDeque<Played>,
}

impl Default for Channel {
    fn default() -> Self {
        Self {
            running: false,
            dry: false,
            since: 0,
            anchor: 0,
            rate: DEFAULT_RATE,
            position: 0,
            done: 0,
            descriptors: VecDeque::new(),
            descriptor_ring: Ring::default(),
            words: Vec::new(),
            reports: VecDeque::new(),
            report_ring: Ring::default(),
            report_word: 0,
            control: 0,
            status: [0; OUTPUTS],
            mask: [0; OUTPUTS],
            bus_width: 0,
            sram_carveout: 0,
            fifo_control: 0,
            played: VecDeque::new(),
        }
    }
}

/// The counts of `rate` thousandths of a frame a second in a second of the
/// counter.
const COUNTS: u128 = FREQUENCY as u128 * 1000;

impl Channel {
    /// The bytes of a frame: the size of a word times the words of a frame.
    fn frame(&self) -> u64 {
        1 << ((self.bus_width & 7).min(2) + ((self.bus_width >> 4) & 7).min(2))
    }

    /// The channel moves on from where it is, at `now`.
    fn anchor(&mut self, now: u64) {
        self.since = now;
        self.anchor = self.position;
    }

    /// The position at the count `now`, if no descriptor ends before.
    fn position_at(&self, now: u64) -> u64 {
        let frames = u128::from(now.saturating_sub(self.since)) * u128::from(self.rate) / COUNTS;
        self.anchor
            .saturating_add((frames as u64).saturating_mul(self.frame()))
    }

    /// The first count at which the position is `position` or more.
    fn count_of(&self, position: u64) -> u64 {
        let frames = position.saturating_sub(self.anchor).div_ceil(self.frame());
        let counts = (u128::from(frames) * COUNTS).div_ceil(u128::from(self.rate));
        self.since.saturating_add(counts as u64)
    }

    /// The end of the descriptor that plays.
    fn end(&self) -> Option<u64> {
        let first = self.descriptors.front()?;
        Some((self.position - u64::from(self.done)).saturating_add(u64::from(first.length)))
    }

    /// The count at which the descriptor that plays ends.
    fn deadline(&self) -> Option<u64> {
        if !self.running || self.dry {
            return None;
        }
        self.end().map(|end| self.count_of(end))
    }

    fn raise(&mut self, bits: u32) {
        for status in &mut self.status {
            *status |= bits;
        }
    }

    fn status(&self, output: usize) -> u32 {
        let error = self.descriptor_ring.error || self.report_ring.error;
        self.status[output] | if error { STATUS_RING_ERROR } else { 0 }
    }

    fn raises(&self, output: usize) -> bool {
        self.status(output) & self.mask[output] != 0
    }

    /// Play up to the count `now`. `silence` writes that many bytes of
    /// silence at an address, for a channel that records. `scale` is the
    /// counts of the engine's counter in one of the machine's.
    fn advance(&mut self, now: u64, scale: u64, mut silence: Option<&mut dyn FnMut(u64, u64)>) {
        while self.running && !self.dry {
            let (Some(&first), Some(end)) = (self.descriptors.front(), self.end()) else {
                self.dry = true;
                self.descriptor_ring.count = self.descriptor_ring.count.saturating_add(1);
                self.raise(STATUS_DESCRIPTORS_EMPTY);
                return;
            };
            let to = self.position_at(now).min(end).max(self.position);
            let bytes = to - self.position;
            if self.done == 0 && first.length != 0 && bytes != 0 {
                self.played.push_back(Played {
                    from: self.position,
                    address: first.address,
                    length: u64::from(first.length),
                });
            }
            if let Some(silence) = &mut silence
                && bytes != 0
            {
                silence(first.address.wrapping_add(u64::from(self.done)), bytes);
            }
            self.position = to;
            // `bytes` is at most the length of the descriptor, 32 bits.
            self.done += bytes as u32;
            if to < end {
                return;
            }
            self.finish(first, self.count_of(end).wrapping_mul(scale));
        }
    }

    /// The first descriptor ended at the count `at` of the engine's counter.
    fn finish(&mut self, first: Descriptor, at: u64) {
        self.done = 0;
        // One of no bytes would repeat for ever at one position.
        if first.flags & FLAG_REPEAT == 0 || first.length == 0 {
            self.descriptors.pop_front();
            self.descriptor_ring.take();
        }
        if self.reports.len() < SLOTS {
            let time = at | COUNTER_TOP;
            self.reports
                .push_back([time as u32, (time >> 32) as u32, 0, first.flags & FLAG_ID]);
            self.report_ring.put();
        } else {
            self.report_ring.fail();
        }
        if self.reports.len() == SLOTS {
            self.raise(STATUS_REPORTS_FULL);
        }
        if first.flags & FLAG_NOTIFY != 0 {
            self.raise(STATUS_DONE);
        }
        while self.played.len() > KEPT_DESCRIPTORS
            || self
                .played
                .front()
                .is_some_and(|old| old.from.saturating_add(old.length + KEPT_BYTES) < self.position)
        {
            self.played.pop_front();
        }
    }

    fn write_descriptor(&mut self, word: u32, now: u64) {
        self.words.push(word);
        let &[low, high, length, flags] = self.words.as_slice() else {
            return;
        };
        self.words.clear();
        if self.descriptors.len() == SLOTS {
            self.descriptor_ring.fail();
            return;
        }
        self.descriptors.push_back(Descriptor {
            address: u64::from(low) | u64::from(high) << 32,
            length,
            flags,
        });
        self.descriptor_ring.put();
        if self.dry {
            self.dry = false;
            self.anchor(now);
        }
    }

    fn read_report(&mut self) -> u32 {
        let Some(report) = self.reports.front() else {
            self.report_ring.fail();
            return 0;
        };
        let word = report[self.report_word];
        self.report_word += 1;
        if self.report_word == report.len() {
            self.report_word = 0;
            self.reports.pop_front();
            self.report_ring.take();
        }
        word
    }

    fn write_control(&mut self, value: u32) {
        self.control = value;
        if value & CONTROL_CLEAR_COUNTS != 0 {
            self.descriptor_ring.count = 0;
            self.report_ring.count = 0;
        }
        if value & CONTROL_RESET_RINGS != 0 {
            let counts = (self.descriptor_ring.count, self.report_ring.count);
            self.descriptors.clear();
            self.words.clear();
            self.reports.clear();
            self.report_word = 0;
            self.done = 0;
            (self.descriptor_ring, self.report_ring) = (Ring::default(), Ring::default());
            (self.descriptor_ring.count, self.report_ring.count) = counts;
        }
    }

    fn set_running(&mut self, running: bool, now: u64) {
        if self.running != running {
            self.running = running;
            self.dry = false;
            self.anchor(now);
        }
    }
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
struct State {
    control: u32,
    channels: Vec<Channel>,
}

impl State {
    /// The counter of the engine at the count `at` of the machine.
    fn counter(&self, at: u64) -> u64 {
        at.wrapping_mul(self.scale()) | COUNTER_TOP
    }

    fn scale(&self) -> u64 {
        if self.control & CONTROL_REFERENCE != 0 {
            1
        } else {
            FAST
        }
    }

    fn power_on() -> Self {
        Self {
            control: CONTROL_REFERENCE,
            channels: vec![Channel::default(); CHANNELS],
        }
    }
}

/// The audio DMA engine.
pub struct Admac {
    name: String,
    state: State,
    counter: Counter,
    read: DmaRead,
    write: DmaWrite,
    irq: Option<Arc<dyn IrqLine>>,
    level: bool,
}

/// Whether the odd channel of a pair is meant.
fn recording(channel: usize) -> bool {
    channel % 2 == 1
}

/// The channel of the port at `offset` in the block of ports at `base`.
fn port(offset: u64, base: u64) -> Option<usize> {
    let pair = (offset.checked_sub(base)? / 4) as usize;
    (pair < CHANNELS / 2).then_some(2 * pair)
}

impl Admac {
    /// The engine `name` on the machine's 24 MHz `counter`, with the memory
    /// that it reaches through its DART stream.
    pub fn new(name: impl Into<String>, counter: Counter, read: DmaRead, write: DmaWrite) -> Self {
        Self {
            name: name.into(),
            state: State::power_on(),
            counter,
            read,
            write,
            irq: None,
            level: false,
        }
    }

    /// Wire the output [`OUTPUT`].
    pub fn set_irq(&mut self, irq: Arc<dyn IrqLine>) {
        self.irq = Some(irq);
        self.level = false;
        self.drive();
    }

    /// The rate of `channel` from now on, in thousandths of a frame a
    /// second. The position does not jump. A rate of 0 is no rate.
    pub fn set_rate(&mut self, channel: usize, rate: u64) {
        let now = self.advance();
        if let Some(channel) = self.state.channels.get_mut(channel)
            && rate != 0
        {
            channel.anchor(now);
            channel.rate = rate;
        }
        self.drive();
    }

    /// Write the reports that are due and raise their interrupt. The result
    /// is the count at which the next one is due.
    pub fn poll(&mut self) -> Option<u64> {
        self.advance();
        self.drive();
        self.state
            .channels
            .iter()
            .filter_map(Channel::deadline)
            .min()
    }

    /// The position of `channel` now, in bytes since the power-on, and
    /// whether it moves.
    pub fn position(&mut self, channel: usize) -> (u64, bool) {
        self.advance();
        self.drive();
        let channel = &self.state.channels[channel];
        (channel.position, channel.running && !channel.dry)
    }

    /// The bytes of a frame of `channel`.
    pub fn frame(&self, channel: usize) -> u64 {
        self.state.channels[channel].frame()
    }

    /// The sound of `channel` from the byte `position`, as guest memory
    /// holds it now. A page that is not mapped, and a position that the
    /// channel has not reached or that is long gone, give silence. The
    /// result is the count of bytes that no mapped page gave.
    pub fn read_sound(&self, channel: usize, position: u64, sound: &mut [u8]) -> usize {
        sound.fill(0);
        let played = &self.state.channels[channel].played;
        let limit = self.state.channels[channel].position;
        let end = position.saturating_add(sound.len() as u64).min(limit);
        let mut missing = sound.len();
        let first = played.partition_point(|piece| piece.from + piece.length <= position);
        for piece in played.range(first..) {
            let mut at = position.max(piece.from);
            let to = end.min(piece.from + piece.length);
            while at < to {
                let address = piece.address.wrapping_add(at - piece.from);
                let count = (to - at).min(PAGE - address % PAGE);
                let start = (at - position) as usize;
                let part = &mut sound[start..start + count as usize];
                if (self.read)(address, part) {
                    missing -= part.len();
                } else {
                    part.fill(0);
                }
                at += count;
            }
            if piece.from >= end {
                break;
            }
        }
        missing
    }

    /// Bring every channel to the count now.
    fn advance(&mut self) -> u64 {
        let now = (self.counter)();
        let scale = self.state.scale();
        let (name, write) = (&self.name, &self.write);
        let mut silence = |mut address: u64, mut bytes: u64| {
            while bytes != 0 {
                let count = bytes.min(PAGE - address % PAGE);
                if !write(address, &[0; PAGE as usize][..count as usize]) {
                    log::debug!("{name}: a page to record into is not mapped");
                }
                address = address.wrapping_add(count);
                bytes -= count;
            }
        };
        for (index, channel) in self.state.channels.iter_mut().enumerate() {
            channel.advance(now, scale, recording(index).then_some(&mut silence as _));
        }
        now
    }

    fn pending(&self) -> bool {
        let mut channels = self.state.channels.iter();
        channels.any(|channel| channel.raises(OUTPUT))
    }

    fn drive(&mut self) {
        let level = self.pending();
        if let Some(irq) = &self.irq
            && level != self.level
        {
            self.level = level;
            irq.set_level(level);
        }
    }

    /// A bit for each pair whose channel, the odd one with `odd`, is so.
    fn pairs(&self, odd: usize, is: impl Fn(&Channel) -> bool) -> u32 {
        let channels = self.state.channels.iter().skip(odd).step_by(2);
        channels
            .enumerate()
            .filter(|(_, channel)| is(channel))
            .fold(0, |bits, (pair, _)| bits | 1 << pair)
    }

    pub fn read_register(&mut self, offset: u64) -> u32 {
        let now = self.advance();
        let output = (offset / 4) as usize % OUTPUTS;
        let value = match offset {
            TX_EN => self.pairs(0, |channel| channel.running),
            RX_EN => self.pairs(1, |channel| channel.running),
            CONTROL => self.state.control,
            TX_INTSTATE..RX_INTSTATE => self.pairs(0, |channel| channel.raises(output)),
            0x40..0x50 => self.pairs(1, |channel| channel.raises(output)),
            COUNTER_LOW => self.state.counter(now) as u32,
            COUNTER_HIGH => (self.state.counter(now) >> 32) as u32,
            TX_SRAM_SIZE | RX_SRAM_SIZE => SRAM_SIZE,
            CHANNEL..TX_DESCRIPTOR => self.read_channel(offset - CHANNEL),
            _ => {
                let report = port(offset, RX_REPORT)
                    .map(|channel| channel + 1)
                    .or_else(|| port(offset, TX_REPORT));
                report.map_or(0, |channel| self.state.channels[channel].read_report())
            }
        };
        self.drive();
        value
    }

    fn read_channel(&self, offset: u64) -> u32 {
        let index = (offset / CHANNEL_STRIDE) as usize;
        let Some(channel) = self.state.channels.get(index) else {
            return 0;
        };
        let output = (offset / 4) as usize % OUTPUTS;
        match offset % CHANNEL_STRIDE {
            CHANNEL_CONTROL => channel.control,
            STATUS..MASK => channel.status(output),
            MASK..0x30 => channel.mask[output],
            BUS_WIDTH => channel.bus_width,
            SRAM_CARVEOUT => channel.sram_carveout,
            FIFO_CONTROL => channel.fifo_control,
            RESIDUE => channel
                .descriptors
                .front()
                .map_or(0, |first| first.length - channel.done),
            DESCRIPTOR_RING => channel
                .descriptor_ring
                .register(channel.descriptors.len(), channel.words.len()),
            REPORT_RING => channel
                .report_ring
                .register(channel.reports.len(), channel.report_word),
            _ => 0,
        }
    }

    pub fn write_register(&mut self, offset: u64, value: u32) {
        let now = self.advance();
        match offset {
            TX_EN | TX_EN_CLR | RX_EN | RX_EN_CLR => {
                let odd = usize::from(offset >= RX_EN);
                let running = matches!(offset, TX_EN | RX_EN);
                let channels = self.state.channels.iter_mut().skip(odd).step_by(2);
                for (_, channel) in channels
                    .enumerate()
                    .filter(|(pair, _)| value & 1 << pair != 0)
                {
                    channel.set_running(running, now);
                }
                // A channel with nothing to play says so at once.
                self.advance();
            }
            CONTROL => self.state.control = value,
            CHANNEL..TX_DESCRIPTOR => self.write_channel(offset - CHANNEL, value, now),
            _ => {
                let descriptor = port(offset, RX_DESCRIPTOR)
                    .map(|channel| channel + 1)
                    .or_else(|| port(offset, TX_DESCRIPTOR));
                if let Some(channel) = descriptor {
                    self.state.channels[channel].write_descriptor(value, now);
                }
            }
        }
        self.drive();
    }

    fn write_channel(&mut self, offset: u64, value: u32, now: u64) {
        let index = (offset / CHANNEL_STRIDE) as usize;
        let Some(channel) = self.state.channels.get_mut(index) else {
            return;
        };
        let output = (offset / 4) as usize % OUTPUTS;
        match offset % CHANNEL_STRIDE {
            CHANNEL_CONTROL => channel.write_control(value),
            STATUS..MASK => channel.status[output] &= !value,
            MASK..0x30 => channel.mask[output] = value,
            BUS_WIDTH => {
                channel.anchor(now);
                channel.bus_width = value;
            }
            SRAM_CARVEOUT => channel.sram_carveout = value,
            FIFO_CONTROL => channel.fifo_control = value,
            DESCRIPTOR_RING if value & RING_ERROR != 0 => channel.descriptor_ring.error = false,
            REPORT_RING if value & RING_ERROR != 0 => channel.report_ring.error = false,
            _ => {}
        }
    }
}

impl BusDevice for Admac {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        for (index, bytes) in data.chunks_mut(4).enumerate() {
            let value = self.read_register((offset & !3) + 4 * index as u64);
            bytes.copy_from_slice(&value.to_le_bytes()[..bytes.len()]);
        }
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        for (index, bytes) in data.chunks(4).enumerate() {
            let mut value = [0; 4];
            value[..bytes.len()].copy_from_slice(bytes);
            self.write_register((offset & !3) + 4 * index as u64, u32::from_le_bytes(value));
        }
    }
}

impl Resettable for Admac {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.state = State::power_on();
        self.drive();
        Ok(())
    }
}

/// The registers, the rings and the position of every channel. The machine's
/// counter is restored before the devices, so a channel goes on from the
/// position that it had.
impl Snapshot for Admac {
    fn state_id(&self) -> String {
        self.name.clone()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        super::save_json(&self.name, &self.state)
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        let state: State = super::load_json(&self.name, state)?;
        let whole = |channel: &Channel| {
            channel.rate != 0
                && channel.descriptors.len() <= SLOTS
                && channel.reports.len() <= SLOTS
                && channel.words.len() < SLOTS
                && channel.report_word < 4
                && u64::from(channel.done) <= channel.position
                && channel
                    .descriptors
                    .front()
                    .map_or(channel.done == 0, |first| channel.done <= first.length)
        };
        if state.channels.len() != CHANNELS || !state.channels.iter().all(whole) {
            return Err(DeviceError::State(format!(
                "{}: a saved state that the engine cannot have",
                self.name
            )));
        }
        self.state = state;
        // The line may be at any level: drive it in any case.
        self.level = !self.pending();
        self.drive();
        Ok(())
    }
}

#[cfg(test)]
mod tests;
