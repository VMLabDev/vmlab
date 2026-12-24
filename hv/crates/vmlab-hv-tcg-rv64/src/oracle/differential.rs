//! The block differential of the JIT forms (DESIGN.md O2, 3e:K2): one
//! random stream on two harts of the same state over two copies of its
//! memory, one with the JIT forms and one with the interpreter of the block
//! form, run in runs of many blocks, and compared after each run: the whole
//! state, the reservation, the wait, the unknown encodings and every byte
//! of the memory.
//!
//! The streams of the integer, memory and FP groups run over a
//! `FlatMemory`, which hands out host pages, so the loads and stores of the
//! compiled side are inline over the fast TLB (G8b). The privileged streams
//! need the CLINT and the interrupt generator of the model's platform: they
//! run over `OracleMemory`, whose lines and clock both harts get between
//! two runs, as `Rv64::step` gives them between two steps.
//!
//! Sources read: none. This file holds no instruction semantics.

use super::stream::{self, Group};
use super::{OracleMemory, from_lockstep};
use crate::exec::{Cpu, Exit};
use vmlab_hv_tcg::{FlatMemory, Memory};

/// What a differential ran.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Differential {
    /// Blocks that the JIT compiled, each run at least once.
    pub blocks: u64,
    /// Runs of compiled code.
    pub runs: u64,
    /// Steps that each side was given (the runs of `RUN` steps).
    pub steps: u64,
    /// Loads and stores of the compiled side inline over the fast TLB.
    pub inline: u64,
}

impl std::ops::AddAssign for Differential {
    fn add_assign(&mut self, other: Self) {
        self.blocks += other.blocks;
        self.runs += other.runs;
        self.steps += other.steps;
        self.inline += other.inline;
    }
}

/// Steps of one run between two comparisons: odd, so that the ends of the
/// runs fall inside the blocks as well as between them.
const RUN: u64 = 97;

/// The differences of the two harts after a run, or `None`.
fn differ<M: Memory>(
    jit: &Cpu<M>,
    interpreter: &Cpu<M>,
    bytes: impl Fn(&Cpu<M>) -> Vec<u8>,
) -> Option<String> {
    let mut found = Vec::new();
    if jit.state != interpreter.state {
        found.push(format!(
            "state:\n  jit         {:x?}\n  interpreter {:x?}",
            jit.state, interpreter.state
        ));
    }
    let reserved = |cpu: &Cpu<M>| cpu.reservation.map(|held| (held.address, held.len));
    if reserved(jit) != reserved(interpreter) {
        found.push(format!(
            "reservation: jit {:x?}, interpreter {:x?}",
            reserved(jit),
            reserved(interpreter)
        ));
    }
    if jit.waiting != interpreter.waiting {
        found.push(format!(
            "wait: jit {}, interpreter {}",
            jit.waiting, interpreter.waiting
        ));
    }
    if jit.unknown != interpreter.unknown {
        found.push(format!(
            "unknown: jit {:?}, interpreter {:?}",
            jit.unknown, interpreter.unknown
        ));
    }
    let (a, b) = (bytes(jit), bytes(interpreter));
    if let Some(at) = a.iter().zip(&b).position(|(x, y)| x != y) {
        found.push(format!(
            "memory at offset {at:#x}: jit {:02x}, interpreter {:02x}",
            a[at], b[at]
        ));
    }
    (!found.is_empty()).then(|| found.join("\n"))
}

/// Run the stream of `group`, `seed` and `count` on both harts for `steps`
/// steps and compare them after every run of `RUN` steps.
pub fn differential(
    group: Group,
    seed: u64,
    count: usize,
    steps: u64,
) -> Result<Differential, String> {
    differential_with(group, seed, count, steps, false)
}

/// `differential` with the replay check of the JIT side on or off (O2): on,
/// the first runs of each compiled block are also replayed on the
/// interpreter, and a difference panics.
pub fn differential_with(
    group: Group,
    seed: u64,
    count: usize,
    steps: u64,
    check: bool,
) -> Result<Differential, String> {
    let stream = stream::stream(group, seed, count);
    let state = from_lockstep(&stream.initial).map_err(|e| e.0)?;
    let context = |run: u64, why: String| {
        format!(
            "{group:?} seed {seed:#x} count {count}, after the run that ends at step {run}: {why}"
        )
    };
    // The privileged streams run on the platform of the model, and then
    // again over a `FlatMemory`, whose host pages put the fast TLB under
    // translation (the platform's accesses fault there, on both sides).
    let mut platform = Differential::default();
    if group == Group::Privileged {
        let make = |jit: bool| {
            let mut cpu = Cpu::new(OracleMemory::new(stream.memory.clone()));
            cpu.state = state.clone();
            cpu.set_jit(jit);
            cpu.set_jit_counting();
            cpu.set_jit_check(jit && check);
            cpu
        };
        let (mut jit, mut interpreter) = (make(true), make(false));
        let drive = |cpu: &mut Cpu<OracleMemory>| {
            let lines = cpu.memory.platform.lines();
            let time = cpu.memory.platform.mtime;
            cpu.lines.set(u64::MAX, false);
            cpu.lines.set(lines, true);
            cpu.lines.set_time(time);
        };
        let mut done = 0;
        while done < steps {
            for cpu in [&mut jit, &mut interpreter] {
                drive(cpu);
                cpu.run(RUN);
                cpu.memory.platform.mtime = cpu.memory.platform.mtime.wrapping_add(RUN);
            }
            done += RUN;
            if let Some(why) = differ(&jit, &interpreter, |cpu| {
                cpu.memory.inner().bytes().to_vec()
            }) {
                return Err(context(done, why));
            }
        }
        let counts = jit.jit_counts();
        platform = Differential {
            blocks: counts.compiled,
            runs: counts.runs,
            steps: done,
            inline: counts.inline,
        };
    }
    let make = |jit: bool| {
        let mut cpu = Cpu::new(FlatMemory::new(
            stream.memory.base,
            stream.memory.bytes().to_vec(),
        ));
        cpu.state = state.clone();
        cpu.set_jit(jit);
        cpu.set_jit_counting();
        cpu.set_jit_check(jit && check);
        cpu
    };
    let (mut jit, mut interpreter) = (make(true), make(false));
    let mut done = 0;
    while done < steps {
        let exits = [jit.run(RUN), interpreter.run(RUN)];
        done += RUN;
        if exits[0] != exits[1] {
            return Err(context(
                done,
                format!("exits: jit {:?}, interpreter {:?}", exits[0], exits[1]),
            ));
        }
        if let Some(why) = differ(&jit, &interpreter, |cpu| cpu.memory.bytes().to_vec()) {
            return Err(context(done, why));
        }
        if exits[0] == Exit::Wait {
            break;
        }
    }
    let counts = jit.jit_counts();
    let mut flat = Differential {
        blocks: counts.compiled,
        runs: counts.runs,
        steps: done,
        inline: counts.inline,
    };
    flat += platform;
    Ok(flat)
}
