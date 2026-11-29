//! The SiFive PLIC of the riscv64 `virt` machine (DESIGN.md V2a): 95
//! sources, seven priority levels, and two contexts per hart, M-mode then
//! S-mode, each with its enables, its threshold, and its claim and
//! complete register.
//!
//! Sources: what QEMU 11.1.3 presents and answers (L10): the properties
//! of its PLIC (the bases of the priorities, the pending bits, the enables
//! and the contexts, their strides, 96 sources, 7 priorities) as `info
//! qtree` lists them, and the probes of
//! `docs/hwref/riscv-virt-devices-oracle.json` (runs `plic` and
//! `plic-contexts`). No other text was read. The model is QEMU's where it
//! differs from what a PLIC is commonly taken to do, because that is what
//! the guests of vmlab run on today (HV-D30):
//!
//! - A source becomes pending at each assert of its input, also one while
//!   the input is already high (run `plic-contexts`, "an input asserted
//!   again while it is high"). A falling input leaves the pending bit as it
//!   is, and a completion does not make a source that is still high pending
//!   again: only the next assert does.
//! - A write of an enable register changes no output. The outputs follow
//!   at the next change of a priority, a threshold, an input, a claim or a
//!   completion.
//! - The enable bit of source 0 holds what is written. Source 0 has no
//!   priority and is never pending.
//! - A completion of any source below 96 ends its claim, whichever context
//!   claimed it.
//!
//! An input is shared: [`Plic::input`] gives each device its own handle of
//! a source, and the source's level is high while any of them is. That is
//! how the four INTx lines of the PCI host carry several functions each
//! (DESIGN.md R4). Each change of a handle while the source's level is
//! high after it is an assert, and makes the source pending: on QEMU the
//! PCI layer drives the PLIC input again at every change of the count of
//! functions that hold the line. So a function that raises while another
//! holds the line is not lost.

use std::sync::Arc;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use super::{restore_json, save_json, word_read, word_write};
use crate::{BusDevice, DeviceError, IrqLine, Resettable, Snapshot};

/// The size of the register block on `virt`.
pub const SIZE: u64 = 0x60_0000;
/// The sources, with source 0, which does not exist.
pub const SOURCES: usize = 96;
const WORDS: usize = SOURCES / 32;
const PRIORITY_MASK: u32 = 7;

const PENDING: u64 = 0x1000;
const ENABLE: u64 = 0x2000;
const ENABLE_STRIDE: u64 = 0x80;
const CONTEXT: u64 = 0x20_0000;
const CONTEXT_STRIDE: u64 = 0x1000;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    priority: Vec<u32>,
    pending: [u32; WORDS],
    claimed: [u32; WORDS],
    enable: Vec<[u32; WORDS]>,
    threshold: Vec<u32>,
}

impl State {
    fn new(contexts: usize) -> Self {
        Self {
            priority: vec![0; SOURCES],
            pending: [0; WORDS],
            claimed: [0; WORDS],
            enable: vec![[0; WORDS]; contexts],
            threshold: vec![0; contexts],
        }
    }
}

pub struct Plic {
    state: State,
    /// One output per context: the external interrupt input of M-mode or
    /// S-mode of a hart.
    outputs: Vec<Arc<dyn IrqLine>>,
    levels: Vec<Option<bool>>,
    /// The levels of the handles of each source, one bit per handle.
    inputs: Vec<u64>,
    handles: Vec<u32>,
}

fn bit(source: usize) -> (usize, u32) {
    (source / 32, 1 << (source % 32))
}

impl Plic {
    /// A PLIC whose contexts drive `outputs`: for hart `h`, context `2h`
    /// is its M-mode and `2h + 1` its S-mode.
    pub fn new(outputs: Vec<Arc<dyn IrqLine>>) -> Arc<Mutex<Self>> {
        let contexts = outputs.len();
        Arc::new(Mutex::new(Self {
            state: State::new(contexts),
            levels: vec![None; contexts],
            outputs,
            inputs: vec![0; SOURCES],
            handles: vec![0; SOURCES],
        }))
    }

    /// A handle of the input of `source` for one device.
    pub fn input(plic: &Arc<Mutex<Self>>, source: usize) -> Arc<dyn IrqLine> {
        assert!(
            (1..SOURCES).contains(&source),
            "the PLIC has the sources 1 to 95"
        );
        let mut this = plic.lock();
        let handle = this.handles[source];
        assert!(handle < 64, "at most 64 devices share a source");
        this.handles[source] += 1;
        Arc::new(Input {
            plic: plic.clone(),
            source,
            bit: 1 << handle,
        })
    }

    /// Drive the input of `source` to `high`, as one device that holds it
    /// alone: every call with `high` is an assert and makes the source
    /// pending, also when the input was high already.
    pub fn set_input(&mut self, source: usize, high: bool) {
        if !(1..SOURCES).contains(&source) {
            return;
        }
        self.inputs[source] = if high { u64::MAX } else { 0 };
        if high {
            self.assert(source);
        }
    }

    /// The handle `bits` of `source` changed to `high`.
    fn drive(&mut self, source: usize, bits: u64, high: bool) {
        if !(1..SOURCES).contains(&source) {
            return;
        }
        let before = self.inputs[source];
        if high {
            self.inputs[source] |= bits;
        } else {
            self.inputs[source] &= !bits;
        }
        if self.inputs[source] != before && self.inputs[source] != 0 {
            self.assert(source);
        }
    }

    fn assert(&mut self, source: usize) {
        let (word, mask) = bit(source);
        self.state.pending[word] |= mask;
        self.update();
    }

    /// The source that context `context` takes now: the pending, enabled
    /// and unclaimed one of the highest priority above the threshold, the
    /// lowest number among equals.
    fn best(&self, context: usize) -> Option<usize> {
        let threshold = self.state.threshold[context];
        let mut best: Option<(u32, usize)> = None;
        for word in 0..WORDS {
            let mut ready = self.state.pending[word]
                & self.state.enable[context][word]
                & !self.state.claimed[word];
            while ready != 0 {
                let source = word * 32 + ready.trailing_zeros() as usize;
                ready &= ready - 1;
                let priority = self.state.priority[source];
                if priority > threshold && best.is_none_or(|(top, _)| priority > top) {
                    best = Some((priority, source));
                }
            }
        }
        best.map(|(_, source)| source)
    }

    fn update(&mut self) {
        for context in 0..self.outputs.len() {
            let level = self.best(context).is_some();
            if self.levels[context] != Some(level) {
                self.levels[context] = Some(level);
                self.outputs[context].set_level(level);
            }
        }
    }

    fn claim(&mut self, context: usize) -> u32 {
        let source = self.best(context);
        if let Some(source) = source {
            let (word, mask) = bit(source);
            self.state.pending[word] &= !mask;
            self.state.claimed[word] |= mask;
        }
        self.update();
        source.map_or(0, |source| source as u32)
    }

    fn complete(&mut self, value: u32) {
        if (value as usize) < SOURCES {
            let (word, mask) = bit(value as usize);
            self.state.claimed[word] &= !mask;
            self.update();
        }
    }

    fn contexts(&self) -> usize {
        self.outputs.len()
    }

    fn read_register(&mut self, offset: u64) -> u32 {
        let contexts = self.contexts() as u64;
        match offset {
            0..PENDING => self
                .state
                .priority
                .get((offset / 4) as usize)
                .copied()
                .unwrap_or(0),
            PENDING..ENABLE => self
                .state
                .pending
                .get(((offset - PENDING) / 4) as usize)
                .copied()
                .unwrap_or(0),
            ENABLE..CONTEXT => {
                let context = (offset - ENABLE) / ENABLE_STRIDE;
                let word = ((offset - ENABLE) % ENABLE_STRIDE / 4) as usize;
                if context < contexts && word < WORDS {
                    self.state.enable[context as usize][word]
                } else {
                    0
                }
            }
            _ => {
                let context = (offset - CONTEXT) / CONTEXT_STRIDE;
                if context >= contexts {
                    return 0;
                }
                match (offset - CONTEXT) % CONTEXT_STRIDE {
                    0 => self.state.threshold[context as usize],
                    4 => self.claim(context as usize),
                    _ => 0,
                }
            }
        }
    }

    fn write_register(&mut self, offset: u64, value: u32) {
        let contexts = self.contexts() as u64;
        match offset {
            0..PENDING => {
                let source = (offset / 4) as usize;
                if (1..SOURCES).contains(&source) {
                    self.state.priority[source] = value & PRIORITY_MASK;
                    self.update();
                }
            }
            PENDING..ENABLE => {}
            ENABLE..CONTEXT => {
                let context = (offset - ENABLE) / ENABLE_STRIDE;
                let word = ((offset - ENABLE) % ENABLE_STRIDE / 4) as usize;
                if context < contexts && word < WORDS {
                    self.state.enable[context as usize][word] = value;
                }
            }
            _ => {
                let context = (offset - CONTEXT) / CONTEXT_STRIDE;
                if context >= contexts {
                    return;
                }
                match (offset - CONTEXT) % CONTEXT_STRIDE {
                    0 => {
                        self.state.threshold[context as usize] = value & PRIORITY_MASK;
                        self.update();
                    }
                    4 => self.complete(value),
                    _ => {}
                }
            }
        }
    }
}

/// The section of a PLIC in a snapshot: its layout, version 1.
const SNAPSHOT_MAGIC: &[u8; 5] = b"PLIC\x01";

/// What a snapshot keeps of a PLIC (card C9): its registers, and the level
/// of each device's handle of each source, so that a device that drives
/// its handle again as it restores asserts nothing that it held at the
/// save.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    state: State,
    inputs: Vec<u64>,
}

impl Plic {
    fn valid(&self, saved: &Saved) -> bool {
        let contexts = self.contexts();
        let state = &saved.state;
        let below = |value: &u32| *value <= PRIORITY_MASK;
        state.priority.len() == SOURCES
            && state.priority[0] == 0
            && state.priority.iter().all(below)
            && state.threshold.len() == contexts
            && state.threshold.iter().all(below)
            && state.enable.len() == contexts
            // Source 0 is never pending nor claimed.
            && state.pending[0] & 1 == 0
            && state.claimed[0] & 1 == 0
            && saved.inputs.len() == SOURCES
            && saved.inputs[0] == 0
    }
}

/// The section key of the PLIC.
pub const STATE_ID: &str = "riscv-plic";

impl Snapshot for Plic {
    fn state_id(&self) -> String {
        STATE_ID.into()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        save_json(
            SNAPSHOT_MAGIC,
            &Saved {
                state: self.state.clone(),
                inputs: self.inputs.clone(),
            },
        )
    }

    /// The outputs are driven again from the restored registers.
    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        let saved: Saved = restore_json(STATE_ID, SNAPSHOT_MAGIC, bytes)?;
        if !self.valid(&saved) {
            return Err(DeviceError::State(format!(
                "{STATE_ID}: the state is not of this PLIC"
            )));
        }
        self.state = saved.state;
        self.inputs = saved.inputs;
        self.levels = vec![None; self.contexts()];
        self.update();
        Ok(())
    }
}

/// One device's handle of a source.
struct Input {
    plic: Arc<Mutex<Plic>>,
    source: usize,
    bit: u64,
}

impl IrqLine for Input {
    fn set_level(&self, high: bool) {
        self.plic.lock().drive(self.source, self.bit, high);
    }
}

/// The registers of a [`Plic`] on the bus.
pub struct PlicRegisters(pub Arc<Mutex<Plic>>);

impl BusDevice for PlicRegisters {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let mut plic = self.0.lock();
        word_read(offset, data, |offset| plic.read_register(offset));
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        let mut plic = self.0.lock();
        word_write(offset, data, |offset, value| {
            plic.write_register(offset, value)
        });
    }
}

impl Resettable for Plic {
    /// The registers go back to zero. The inputs are the devices' and stay:
    /// a source whose input is high is not pending until its next edge, as
    /// after QEMU's reset.
    fn reset(&mut self) -> Result<(), DeviceError> {
        let contexts = self.contexts();
        self.state = State::new(contexts);
        self.levels = vec![None; contexts];
        self.update();
        Ok(())
    }
}
