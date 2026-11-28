//! The lockstep of the CPU interface of a GICv3 against QEMU
//! (phase-aarch64-v8x DESIGN.md V11). `just tcg-a64-gicv3-lockstep` in `hv/`
//! builds the plugin and runs this.
//!
//! Usage:
//!   a64_gicv3_lockstep --plugin <a64lock.so> --dir <scratch directory>
//!       [--qemu <binary>] [--rounds N] [--ops N] [--seed S]
//!       [--from N] [--cut N]
//!
//! `--from` makes the rounds before that one and runs none of them, and
//! `--cut` runs only the first that many operations of each round: the
//! two find the operation of a round that a difference or a failure of
//! QEMU follows.
//!
//! QEMU runs `-machine virt,gic-version=3,its=off -cpu cortex-a53` with the
//! plugin, and our CPU follows its stream with the CPU interface of our
//! GICv3 (`vmlab_hv_devices::gicv3`) behind the system register hook, as the
//! `virt` machine wires it. Nothing outside the guest sees the CPU
//! interface (QEMU's gdbstub lists no `ICC_` register), so its registers are
//! compared through the general registers that the stream reads them into.
//!
//! Each round resets QEMU and our controller, then makes interrupts pending
//! with the same random configuration on both sides: QEMU runs a prelude of
//! stores to its distributor and to the redistributor of its CPU (the group,
//! the enable, the priority and the pending bit of each SGI and PPI and of
//! 32 SPIs), and our controller takes the same writes on its bus. No timer
//! and no device runs, so what is pending is the same at every instruction
//! on both sides. The stream is random `MRS` and `MSR` of the `ICC_`
//! registers with random priorities, masks, binary points, groups and
//! controls: the acknowledges, the ends and the deactivations of what it
//! acknowledged, the highest pending interrupts, the running priority, the
//! active priorities and SGIs to its own CPU. PSTATE masks IRQ and FIQ, so
//! neither side takes an interrupt: an acknowledge reads what the CPU
//! interface would deliver. The first difference stops the run with exit
//! code 1.
//!
//! QEMU 11.1.3 can end on an assertion of its own CPU interface (a group 1
//! binary point of 0 in `icc_gprio_mask`), after a state that its
//! `system_reset` keeps from earlier rounds: the round where it does is
//! named, a new QEMU starts, and the run goes on. More than 1 % of such
//! rounds fails the run.
//!
//! QEMU is the test oracle only (S6). Nothing here is a product path.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use parking_lot::Mutex;
use vmlab_hv_devices::gicv3::{self, Gicv3, icc};
use vmlab_hv_devices::{BusDevice, IrqLine, Resettable};
use vmlab_hv_tcg::FlatMemory;
use vmlab_hv_tcg_aarch64::oracle::follow::{Follower, Outcome, Round};
use vmlab_hv_tcg_aarch64::oracle::leader::{Leader, Options, RAM_BASE};
use vmlab_hv_tcg_aarch64::oracle::{CPSR_EL1H, Core, asm};
use vmlab_hv_tcg_aarch64::{Cpu, State};

type Failure = Box<dyn std::error::Error>;

const RAM_MIB: u32 = 64;
const PRELUDE: u64 = RAM_BASE + 0x100_0000;
const IMAGE: u64 = RAM_BASE + 0x200_0000;
const STACK: u64 = RAM_BASE + 0x300_0000;
/// The bytes from `IMAGE` that a stream can fill.
const IMAGE_AREA: usize = 0x1_0000;
const GICD: u64 = 0x0800_0000;
const GICR: u64 = 0x080a_0000;
const SGI_FRAME: u64 = 0x1_0000;
const MACHINE: &str = "virt,gic-version=3,its=off";

/// xorshift64*: the streams of a seed are the same on every run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

struct NoLine;

impl IrqLine for NoLine {
    fn set_level(&self, _high: bool) {}
}

/// `STR W2, [X1]`.
const STORE: u32 = 0xb900_0022;

/// The configuration of a round: register writes of the distributor and
/// of the redistributor of CPU 0, as (guest address, value).
fn configuration(rng: &mut Rng) -> Vec<(u64, u32)> {
    let rd = GICR;
    let sgi = GICR + SGI_FRAME;
    let mut writes = vec![
        // Both groups on, most of the time.
        (
            GICD,
            if rng.below(8) == 0 {
                rng.below(4) as u32
            } else {
                3
            },
        ),
        // The redistributor awake.
        (rd + 0x14, 0),
        // SGIs and PPIs: group, enable, priorities, configuration of the
        // PPIs, pending.
        (sgi + 0x80, rng.next() as u32),
        (sgi + 0x100, rng.next() as u32),
        (sgi + 0xc04, rng.next() as u32 & 0xaaaa_aaaa),
        // SPIs 32 to 63, routed to CPU 0 (the reset value of IROUTER).
        (GICD + 0x84, rng.next() as u32),
        (GICD + 0x104, rng.next() as u32),
    ];
    for word in 0..8 {
        writes.push((sgi + 0x400 + word * 4, rng.next() as u32));
        writes.push((GICD + 0x420 + word * 4, rng.next() as u32));
    }
    // Few pending interrupts, so that an acknowledge has a choice that the
    // priorities decide and the stream runs out of them.
    let sparse = |rng: &mut Rng| (rng.next() & rng.next() & rng.next()) as u32;
    writes.push((sgi + 0x200, sparse(rng)));
    writes.push((GICD + 0x204, sparse(rng)));
    writes
}

/// The words that make QEMU's controller take `writes`. A zero word after
/// them ends the prelude at the exception vector.
fn prelude(writes: &[(u64, u32)]) -> Vec<u32> {
    let mut words = Vec::new();
    for (address, value) in writes {
        words.extend(asm::load(1, *address));
        words.extend(asm::load(2, u64::from(*value)));
        words.push(STORE);
    }
    words
}

/// Our controller takes `writes` on its bus.
fn configure(gic: &Arc<Mutex<Gicv3>>, writes: &[(u64, u32)]) {
    let mut distributor = gicv3::Distributor(gic.clone());
    let mut redistributors = gicv3::Redistributors(gic.clone());
    for (address, value) in writes {
        let bytes = value.to_le_bytes();
        if *address >= GICR {
            redistributors.write(address - GICR, &bytes);
        } else {
            distributor.write(address - GICD, &bytes);
        }
    }
}

/// What a stream does, for the counts of the report.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Op {
    Mask,
    BinaryPoint,
    Control,
    GroupEnable,
    Acknowledge,
    End,
    Deactivate,
    Pending,
    Running,
    ActivePriority,
    Sgi,
    Read,
}

/// The stream of a round: `ops` operations. X2 holds the last acknowledge
/// of group 0 and X3 that of group 1, which the ends and the deactivations
/// write back.
/// Also the end of each operation in the words.
fn stream(rng: &mut Rng, ops: usize) -> (Vec<u32>, Vec<Op>, Vec<usize>) {
    let mut words = Vec::new();
    let mut kinds = Vec::new();
    let mut boundaries = Vec::new();
    let reads = [
        icc::PMR,
        icc::BPR0,
        icc::BPR1,
        icc::CTLR,
        icc::SRE,
        icc::IGRPEN0,
        icc::IGRPEN1,
        icc::AP0R0,
        icc::AP1R0,
    ];
    for _ in 0..ops {
        let rt = 4 + rng.below(6) as u32;
        let op = match rng.below(24) {
            0..=2 => {
                // Priority masks mostly in the range of the priorities.
                words.extend(asm::load(1, rng.below(0x100)));
                words.push(asm::msr(icc::PMR, 1));
                Op::Mask
            }
            3 | 4 => {
                // BPR1 takes 0 to 7: QEMU stops on an assertion at a group 1
                // binary point of 0, which a write of 8 leaves.
                let (register, most) = if rng.below(2) == 0 {
                    (icc::BPR0, 16)
                } else {
                    (icc::BPR1, 8)
                };
                words.extend(asm::load(1, rng.below(most)));
                words.push(asm::msr(register, 1));
                Op::BinaryPoint
            }
            5 => {
                words.extend(asm::load(1, rng.below(0x1_0000)));
                words.push(asm::msr(icc::CTLR, 1));
                Op::Control
            }
            6 | 7 => {
                let register = if rng.below(2) == 0 {
                    icc::IGRPEN0
                } else {
                    icc::IGRPEN1
                };
                // Mostly on, sometimes another bit.
                let value = match rng.below(6) {
                    0 => 0,
                    1 => rng.below(4),
                    _ => 1,
                };
                words.extend(asm::load(1, value));
                words.push(asm::msr(register, 1));
                Op::GroupEnable
            }
            8..=11 => {
                if rng.below(2) == 0 {
                    words.push(asm::mrs(3, icc::IAR1));
                } else {
                    words.push(asm::mrs(2, icc::IAR0));
                }
                Op::Acknowledge
            }
            12..=14 => {
                if rng.below(2) == 0 {
                    words.push(asm::msr(icc::EOIR1, 3));
                } else {
                    words.push(asm::msr(icc::EOIR0, 2));
                }
                Op::End
            }
            15 => {
                words.push(asm::msr(icc::DIR, 2 + rng.below(2) as u32));
                Op::Deactivate
            }
            16 | 17 => {
                let register = [icc::HPPIR0, icc::HPPIR1][rng.below(2) as usize];
                words.push(asm::mrs(rt, register));
                Op::Pending
            }
            18 => {
                words.push(asm::mrs(rt, icc::RPR));
                Op::Running
            }
            19 => {
                // A write of 0 drops every active priority of the group.
                let register = if rng.below(2) == 0 {
                    icc::AP0R0
                } else {
                    icc::AP1R0
                };
                if rng.below(3) == 0 {
                    words.push(asm::msr(register, 31));
                } else {
                    words.push(asm::mrs(rt, register));
                }
                Op::ActivePriority
            }
            20 | 21 => {
                // An SGI to this CPU (affinity 0.0.0, target list bit 0),
                // or with IRM to every other CPU, which is none.
                let id = rng.below(16);
                let irm = u64::from(rng.below(8) == 0) << 40;
                let register = [icc::SGI1R, icc::SGI0R, icc::ASGI1R][rng.below(3) as usize];
                words.extend(asm::load(1, id << 24 | 1 | irm));
                words.push(asm::msr(register, 1));
                Op::Sgi
            }
            _ => {
                words.push(asm::mrs(rt, reads[rng.below(reads.len() as u64) as usize]));
                Op::Read
            }
        };
        kinds.push(op);
        boundaries.push(words.len());
    }
    (words, kinds, boundaries)
}

fn bytes(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

/// Whether `word` is an `MRS` of `ICC_IAR0_EL1` or `ICC_IAR1_EL1`.
fn acknowledge(word: u32) -> Option<usize> {
    let encoding = ((word >> 5) & 0xffff) as u16;
    (word & 0xffe0_0000 == 0xd520_0000 && matches!(encoding, icc::IAR0 | icc::IAR1))
        .then_some((word & 31) as usize)
}

fn main() -> Result<(), Failure> {
    let mut qemu = "qemu-system-aarch64".to_string();
    let mut plugin = None;
    let mut directory = None;
    let mut rounds = 200u64;
    let mut ops = 60usize;
    let mut seed = 1u64;
    let mut from = 0u64;
    let mut cut = usize::MAX;
    let mut args = std::env::args().skip(1);
    while let Some(name) = args.next() {
        let value = args.next().ok_or_else(|| format!("{name} needs a value"))?;
        match name.as_str() {
            "--qemu" => qemu = value,
            "--plugin" => plugin = Some(PathBuf::from(value)),
            "--dir" => directory = Some(PathBuf::from(value)),
            "--rounds" => rounds = value.parse()?,
            "--ops" => ops = value.parse()?,
            "--seed" => seed = value.parse()?,
            "--from" => from = value.parse()?,
            "--cut" => cut = value.parse()?,
            other => return Err(format!("unknown argument {other}").into()),
        }
    }
    let plugin = plugin.ok_or("give --plugin <a64lock.so>")?;
    let directory = directory.ok_or("give --dir <scratch directory>")?;
    let started = Instant::now();

    let options = Options {
        machine: Some(MACHINE.into()),
        ..Options::default()
    };
    let mut leader = Leader::start_options(&qemu, &plugin, &directory, RAM_MIB, &options)?;
    let ram = leader.memory(RAM_BASE, RAM_MIB as usize * 1024 * 1024)?;
    let mut cpu = Cpu::new(FlatMemory::new(RAM_BASE, ram), State::reset(RAM_BASE));
    let gic = Gicv3::new(
        "gicv3",
        vec![gicv3::CpuLines {
            irq: Arc::new(NoLine),
            fiq: Arc::new(NoLine),
        }],
        256,
    );
    {
        let gic = gic.clone();
        cpu.hooks.register = Some(Arc::new(move |state, encoding, write| {
            gic.lock()
                .system_register(0, state.context.el, encoding, write)
        }));
    }
    println!("JIT: {}", if cpu.jit_enabled() { "on" } else { "off" });
    let mut follower = Follower::new(leader, cpu);
    let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let mut verified_total = 0u64;
    let mut ops_total: BTreeMap<Op, u64> = BTreeMap::new();
    let mut acknowledged = [0u64; 2];
    let mut ends: BTreeMap<String, u64> = BTreeMap::new();
    let mut qemu_failures = Vec::new();
    for round in 0..rounds {
        let writes = configuration(&mut rng);
        if round < from {
            stream(&mut rng, ops);
            continue;
        }
        follower.leader.reset()?;
        follower.leader.prelude(PRELUDE, &prelude(&writes))?;
        gic.lock().reset()?;
        configure(&gic, &writes);
        let (mut words, kinds, boundaries) = stream(&mut rng, ops);
        if let Some(end) = boundaries.get(cut.saturating_sub(1)).filter(|_| cut > 0) {
            words.truncate(*end);
        } else if cut == 0 {
            words.clear();
        }
        if words.is_empty() {
            continue;
        }
        for kind in &kinds {
            *ops_total.entry(*kind).or_default() += 1;
        }
        let mut start = Core {
            x: [0; 31],
            sp: STACK,
            pc: IMAGE,
            cpsr: CPSR_EL1H,
        };
        start.x[2] = 1023;
        start.x[3] = 1023;
        let budget = words.len() as u64;
        let outcome = follower.run(&Round {
            memory: vec![(IMAGE, bytes(&words))],
            start,
            vectors: None,
            budget,
            visits: 2,
            exempt: (0, 0),
            reset: false,
        });
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(error) => {
                // QEMU ended, on an assertion of its own CPU interface
                // that needs state which its reset leaves (a group 1
                // binary point of 0). Nothing of the round is compared:
                // name it, start a new QEMU and go on.
                println!("round {round} (seed {seed}): QEMU failed: {error}");
                println!("  configuration: {writes:x?}");
                println!("  stream: {:08x?}", words);
                qemu_failures.push(round);
                if qemu_failures.len() as u64 > rounds / 100 + 1 {
                    println!("QEMU failed in more than 1 % of the rounds: {qemu_failures:?}");
                    std::process::exit(1);
                }
                follower.leader =
                    Leader::start_options(&qemu, &plugin, &directory, RAM_MIB, &options)?;
                // The new QEMU has none of the words that the rounds left
                // behind their images: clear them on both sides.
                follower.load_memory(IMAGE, &vec![0; IMAGE_AREA])?;
                continue;
            }
        };
        let verified = match outcome {
            Outcome::Agreed { end, verified } => {
                *ends.entry(format!("{end:?}")).or_default() += 1;
                verified
            }
            Outcome::Differed {
                difference,
                verified,
            } => {
                println!("round {round} (seed {seed}): {}", difference.what);
                if let Some((encoding, before)) = difference.instruction {
                    println!("  at {:#x}: {encoding:08x}", before.pc);
                }
                if let Some(qemu) = difference.qemu {
                    for n in 0..31 {
                        if qemu.x[n] != difference.ours.x[n] {
                            println!(
                                "  x{n}: ours {:#x}, QEMU {:#x}",
                                difference.ours.x[n], qemu.x[n]
                            );
                        }
                    }
                }
                println!("  configuration: {writes:x?}");
                println!(
                    "  {} instructions of the round agreed before it",
                    verified.len()
                );
                std::process::exit(1);
            }
        };
        verified_total += verified.len() as u64;
        for item in &verified {
            if let Some(rt) = acknowledge(item.encoding)
                && item.after.x[rt] < 1020
            {
                let group1 = ((item.encoding >> 5) & 0xffff) as u16 == icc::IAR1;
                acknowledged[usize::from(group1)] += 1;
            }
        }
    }
    println!(
        "gicv3 lockstep, seed {seed}: {rounds} rounds, {verified_total} instructions agreed with QEMU ({MACHINE}), in {:.1} s",
        started.elapsed().as_secs_f64()
    );
    println!("operations: {ops_total:?}");
    println!(
        "acknowledges that returned an interrupt: {} of group 0, {} of group 1",
        acknowledged[0], acknowledged[1]
    );
    println!("round ends: {ends:?}");
    println!(
        "rounds where QEMU failed on its own assertion and nothing was compared: {qemu_failures:?}"
    );
    Ok(())
}
