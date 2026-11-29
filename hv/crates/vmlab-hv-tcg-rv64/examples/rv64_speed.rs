//! The speed of the Sail C model and of the run loop of cards C1, C2 and C3
//! (DESIGN.md O1 and R9 ask for both): a three-instruction loop, and the
//! integer streams of the lockstep, each side alone; for the core also a
//! loop of a load, a store and an AMO, and the memory streams; and the
//! streams of the FP group on both sides. Run it under the reserved-core
//! pin of the bench (`scripts/pinned.py`).
//!
//! Environment: VMLAB_SAIL_ORACLE and VMLAB_SAIL_CONFIG.
use std::time::Instant;
use vmlab_hv_lockstep::sail::Sail;
use vmlab_hv_lockstep::{Memory, StepCpu};
use vmlab_hv_tcg_rv64::oracle::stream::{self, Group};
use vmlab_hv_tcg_rv64::oracle::{Compared, Rv64, executed};
use vmlab_hv_tcg_rv64::{Cpu, Exception, Exit};

/// `loop: addi x2, x2, 1; addi x1, x1, -1; bnez x1, loop; ecall`, with x1
/// the count of iterations.
fn loop_image() -> Memory {
    let words = [0x0011_0113u32, 0xfff0_8093, 0xfe00_9ce3, 0x0000_0073];
    let mut bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    bytes.resize(stream::IMAGE, 0);
    Memory::new(stream::BASE, bytes).unwrap()
}

/// `loop: ld x3, 0(x10); addi x3, x3, 1; sd x3, 0(x10); amoadd.d x0, x5,
/// (x11); addi x1, x1, -1; bnez x1, loop; ecall`, with x1 the count, x10 and
/// x11 two words of data and x5 = 1.
fn memory_loop_image() -> Memory {
    let words = [
        0x0005_3183u32,
        0x0011_8193,
        0x0035_3023,
        0x0055_b02f,
        0xfff0_8093,
        0xfe00_96e3,
        0x0000_0073,
    ];
    let mut bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    bytes.resize(stream::IMAGE, 0);
    Memory::new(stream::BASE, bytes).unwrap()
}

fn main() {
    let iterations = 20_000_000u64;
    // The core: the loop.
    let memory = loop_image();
    let mut cpu = Cpu::new(vmlab_hv_tcg_rv64::oracle::OracleMemory::new(memory.clone()));
    cpu.state.x[1] = iterations;
    let started = Instant::now();
    cpu.trap_exits = true;
    let exit = cpu.run(u64::MAX);
    let seconds = started.elapsed().as_secs_f64();
    assert!(matches!(exit, Exit::Trap(trap) if trap.cause == Exception::MachineCall));
    let instructions = cpu.state.instret;
    println!(
        "core loop: {instructions} instructions in {seconds:.3} s, {:.1} MIPS",
        instructions as f64 / seconds / 1e6
    );

    // The core: the streams, each run once (translation included).
    let integer = Streams::new(Group::Integer, 0x5eed_0000);
    integer.core("core streams");
    let fp = Streams::new(Group::Fp, 0x5eed_c300);
    fp.core("core fp streams");

    // The core: the loop of a load, a store and an AMO (card C2).
    let mut cpu = Cpu::new(vmlab_hv_tcg_rv64::oracle::OracleMemory::new(
        memory_loop_image(),
    ));
    let memory_iterations = 2_000_000u64;
    cpu.state.x[1] = memory_iterations;
    cpu.state.x[5] = 1;
    cpu.state.x[10] = stream::BASE + 0x8000;
    cpu.state.x[11] = stream::BASE + 0x8008;
    let started = Instant::now();
    cpu.trap_exits = true;
    let exit = cpu.run(u64::MAX);
    let seconds = started.elapsed().as_secs_f64();
    assert!(matches!(exit, Exit::Trap(trap) if trap.cause == Exception::MachineCall));
    println!(
        "core memory loop: {} instructions in {seconds:.3} s, {:.1} MIPS",
        cpu.state.instret,
        cpu.state.instret as f64 / seconds / 1e6
    );

    // The core: the memory streams, each run once.
    let memory_streams: Vec<_> = (0..2000u64)
        .map(|seed| stream::stream(Group::Memory, 0x5eed_0000 + seed, 512))
        .collect();
    let memory_steps: Vec<u64> = memory_streams
        .iter()
        .map(|s| executed(s, 1 << 20).unwrap().steps)
        .collect();
    let memory_total: u64 = memory_steps.iter().sum();
    let started = Instant::now();
    for (s, n) in memory_streams.iter().zip(&memory_steps) {
        let mut cpu = Rv64::new(s.memory.clone());
        cpu.reset(&s.initial, &s.memory).unwrap();
        let mut core = Cpu::new(vmlab_hv_tcg_rv64::oracle::OracleMemory::new(
            s.memory.clone(),
        ));
        core.state = cpu.cpu().state.clone();
        core.run(*n);
    }
    let seconds = started.elapsed().as_secs_f64();
    println!(
        "core memory streams: {memory_total} instructions in {seconds:.3} s, {:.1} MIPS (each block translated once)",
        memory_total as f64 / seconds / 1e6
    );

    // The Sail C model: the loop, shorter, then the streams.
    let library = std::env::var_os("VMLAB_SAIL_ORACLE").expect("VMLAB_SAIL_ORACLE");
    let config = std::env::var_os("VMLAB_SAIL_CONFIG").expect("VMLAB_SAIL_CONFIG");
    let mut sail =
        Compared::new(Sail::open(library.as_ref(), config.as_ref(), memory.clone()).unwrap());
    let sail_iterations = 1_000_000u64;
    let mut state = sail.state().unwrap();
    state.pc = stream::BASE;
    state.gpr[1] = sail_iterations;
    sail.reset(&state, &memory).unwrap();
    let started = Instant::now();
    for _ in 0..sail_iterations * 3 {
        sail.step().unwrap();
    }
    let seconds = started.elapsed().as_secs_f64();
    println!(
        "sail loop: {} instructions in {seconds:.3} s, {:.3} MIPS",
        sail_iterations * 3,
        (sail_iterations * 3) as f64 / seconds / 1e6
    );
    integer.sail(&mut sail, "sail streams");
    fp.sail(&mut sail, "sail fp streams");
}

/// 2,000 streams of 512 instructions of a group and the count of
/// instructions on the path of each.
struct Streams {
    streams: Vec<stream::Stream>,
    steps: Vec<u64>,
    total: u64,
}

impl Streams {
    fn new(group: Group, seed: u64) -> Self {
        let streams: Vec<_> = (0..2000u64)
            .map(|n| stream::stream(group, seed + n, 512))
            .collect();
        let steps: Vec<u64> = streams
            .iter()
            .map(|s| executed(s, 1 << 20).unwrap().steps)
            .collect();
        let total = steps.iter().sum();
        Self {
            streams,
            steps,
            total,
        }
    }

    /// Each stream run once on the core, translation included.
    fn core(&self, name: &str) {
        let started = Instant::now();
        for (s, n) in self.streams.iter().zip(&self.steps) {
            let mut cpu = Rv64::new(s.memory.clone());
            cpu.reset(&s.initial, &s.memory).unwrap();
            let mut core = Cpu::new(vmlab_hv_tcg_rv64::oracle::OracleMemory::new(
                s.memory.clone(),
            ));
            core.state = cpu.cpu().state.clone();
            core.run(*n);
        }
        let seconds = started.elapsed().as_secs_f64();
        println!(
            "{name}: {} instructions in {seconds:.3} s, {:.1} MIPS (each block translated once)",
            self.total,
            self.total as f64 / seconds / 1e6
        );
    }

    fn sail(&self, sail: &mut impl StepCpu, name: &str) {
        let started = Instant::now();
        for (s, n) in self.streams.iter().zip(&self.steps) {
            sail.reset(&s.initial, &s.memory).unwrap();
            for _ in 0..*n {
                sail.step().unwrap();
            }
        }
        let seconds = started.elapsed().as_secs_f64();
        println!(
            "{name}: {} instructions in {seconds:.3} s, {:.3} MIPS",
            self.total,
            self.total as f64 / seconds / 1e6
        );
    }
}
