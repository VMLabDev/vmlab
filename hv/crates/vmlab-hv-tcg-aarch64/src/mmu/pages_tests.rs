//! Programs on pages of 16K (macos-m1 card #3836) whose
//! accesses in the interpreter, in the loop and in compiled code must do what
//! they do on a CPU that keeps nothing.

use crate::mmu::{Kind, Mmu, Regime};
use crate::oracle::asm;
use crate::shootdown::Shootdown;
use crate::sysreg::{self, V8_5, reg, sctlr};
use crate::{Cpu, State, Stop, gxf};
use std::sync::Arc;
use vmlab_hv_tcg::{FlatMemory, Memory};

const BASE: u64 = 0x4000_0000;
const SIZE: u64 = 0x8_0000;
const CODE: u64 = BASE;
/// Where the events are, after the programs.
const EVENTS: u64 = CODE + 0x3000;
const VECTORS: u64 = BASE + 0x4000;
const GUARDED_VECTORS: u64 = VECTORS + 0x800;
const TABLES: u64 = BASE + 0x8000;
const DATA: u64 = BASE + 0x4_0000;
/// Two address spaces, each with an ASID, and the upper half.
const LOWER: u64 = 0x40_0020_0000;
const BLOCK: u64 = 0x40_0800_0000;
const UPPER: u64 = 0xffff_ff80_0020_0000;
const PAGE: u64 = 1 << 14;
/// The 16K pages at `LOWER` and at `UPPER` that the tests map.
const SLOTS: u64 = 6;

const AF: u64 = 1 << 10;
const USER: u64 = 1 << 6;
const READ_ONLY: u64 = 1 << 7;
const NOT_GLOBAL: u64 = 1 << 11;
const DEVICE: u64 = 1 << 2;
const PXN: u64 = 1 << 53;
const UXN: u64 = 1 << 54;
const DSB_ISH: u32 = 0xd503_3b9f;
const STAY: u32 = 0x1400_0000;

const VMALLE1IS: u16 = 0x0418;
const VMALLE1: u16 = 0x0438;
const VAE1IS: u16 = 0x0419;
const VAE1: u16 = 0x0439;
const ASIDE1IS: u16 = 0x041a;
const ASIDE1: u16 = 0x043a;
const VAAE1IS: u16 = 0x041b;
const VAAE1: u16 = 0x043b;
const RVAE1IS: u16 = 0x0411;
const RVAE1: u16 = 0x0431;
const RVAAE1IS: u16 = 0x0413;
const RVAAE1: u16 = 0x0433;
/// The events of a program: `op, x23`, a barrier and an endless loop.
const EVENT_OPS: [u16; 12] = [
    VMALLE1, VMALLE1IS, VAE1, VAE1IS, ASIDE1, ASIDE1IS, VAAE1, VAAE1IS, RVAE1, RVAE1IS, RVAAE1,
    RVAAE1IS,
];

/// The argument of a `TLBI` by range of 16K pages from the one of `va`:
/// `(num + 1) * 2^(5 * scale + 1)` pages.
fn range(va: u64, scale: u64, num: u64, asid: u64) -> u64 {
    asid << 48 | 2 << 46 | scale << 44 | num << 39 | va >> 14 & ((1 << 37) - 1)
}

/// The argument of a `TLBI` by address.
fn page(va: u64, asid: u64) -> u64 {
    asid << 48 | va >> 12 & ((1 << 44) - 1)
}

/// The handler of an exception: x22 takes in the syndrome and the address,
/// and the program goes on after the instruction, or at x30 where the fault
/// was a fetch.
fn handler(esr: u16, far: u16, elr: u16) -> Vec<u32> {
    let add = |rd: u32, rn: u32, rm: u32| 0x8b00_0000 | rm << 16 | rn << 5 | rd;
    let mut words = vec![
        asm::mrs(21, esr),
        // ror x22, x22, #7
        0x93c0_0000 | 22 << 16 | 7 << 10 | 22 << 5 | 22,
        asm::eor(22, 22, 21),
        asm::mrs(20, far),
        add(22, 22, 20),
        asm::mrs(20, elr),
        asm::add(20, 20, 4),
        asm::lsr(21, 21, 27),
        // sub x21, x21, #0x10
        0xd100_0000 | 0x10 << 10 | 21 << 5 | 21,
        asm::cbnz(21, 2),
        asm::orr(20, 31, 30),
        asm::msr(elr, 20),
        asm::ERET,
    ];
    words.resize(32, STAY);
    words
}

/// How a CPU makes its instructions.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    /// One by one.
    Steps,
    /// The loop, and nothing kept when a round starts.
    Fresh,
    Loop,
    Compiled,
}

/// The CPU model and the level that the tests run at. macOS runs its kernel
/// at EL2 of the last one.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Host {
    V85,
    AppleEl1,
    AppleEl2,
}

impl Host {
    fn apple(self) -> bool {
        self != Host::V85
    }

    fn regime(self) -> Regime {
        match self {
            Host::AppleEl2 => Regime::El20,
            _ => Regime::El10,
        }
    }

    /// PSTATE at the level of the kernel, with every interrupt masked.
    fn kernel(self) -> u32 {
        match self {
            Host::AppleEl2 => 0x3c9,
            _ => 0x3c5,
        }
    }

    /// The permission registers of SPRR, of EL0 and of the kernel.
    fn perms(self) -> [usize; 2] {
        match self {
            Host::AppleEl2 => [gxf::perm::EL20, gxf::perm::EL2],
            _ => [gxf::perm::EL0, gxf::perm::EL1],
        }
    }
}

struct Machine {
    host: Host,
    cpu: Cpu<FlatMemory>,
    /// Another CPU, for the events of the machine.
    other: Cpu<FlatMemory>,
    way: Way,
    next_table: u64,
    roots: [u64; 3],
}

impl Machine {
    fn new(way: Way, host: Host, programs: &[Vec<u32>]) -> Self {
        let mut data = vec![0u8; SIZE as usize];
        let mut put = |at: u64, words: &[u32]| {
            let at = (at - BASE) as usize;
            data[at..at + 4 * words.len()].copy_from_slice(&asm::bytes(words));
        };
        for (n, program) in programs.iter().enumerate() {
            let mut words = program.clone();
            words.push(STAY);
            assert!(words.len() <= 32);
            put(CODE + 0x80 * n as u64, &words);
        }
        for (n, op) in EVENT_OPS.iter().enumerate() {
            put(
                EVENTS + 0x10 * n as u64,
                &[asm::sys(*op, 23), DSB_ISH, asm::ISB, STAY],
            );
        }
        let plain = handler(asm::reg::ESR_EL1, asm::reg::FAR_EL1, asm::reg::ELR_EL1);
        let guarded = handler(gxf::ESR_GL1, gxf::FAR_GL1, gxf::ELR_GL1);
        for entry in 0..16 {
            put(VECTORS + 0x80 * entry, &plain);
            put(GUARDED_VECTORS + 0x80 * entry, &guarded);
        }
        // Something to call in each 4K page, where no store of a test goes.
        for at in (DATA..BASE + SIZE).step_by(0x1000) {
            put(at + 0x800, &[asm::RET]);
        }
        let mut state = match host {
            Host::V85 => State::reset_as(CODE, &V8_5),
            Host::AppleEl1 => State::reset_as(CODE, &sysreg::APPLE_M1_ICESTORM),
            Host::AppleEl2 => State::reset_at_el2(CODE, &sysreg::APPLE_M1_ICESTORM),
        };
        let [sctlr_row, tcr, _, ttbr1, mair] = host.regime().rows();
        let regs = &mut state.system.regs;
        regs[reg::VBAR_EL1] = VECTORS;
        if host == Host::AppleEl2 {
            regs[reg::VBAR_EL2] = VECTORS;
            regs[reg::HCR_EL2] = sysreg::HCR_RW | sysreg::HCR_E2H | sysreg::HCR_TGE;
        }
        regs[tcr] = 25 | 2 << 14 | 25 << 16 | 1 << 30 | 2 << 32 | 1 << 36;
        regs[mair] = 0x04ff;
        if host.apple() {
            state.gxf.sprr_config = gxf::config::EN;
            state.gxf.gxf_config = gxf::GXF_EN;
            state.gxf.banks[0].vbar = GUARDED_VECTORS;
            state.gxf.banks[1].vbar = GUARDED_VECTORS;
        }
        assert!(state.set_cpsr(host.kernel()));
        let shootdown = Arc::new(Shootdown::new(2));
        let mut other = Cpu::new(FlatMemory::new(BASE, data.clone()), state.clone());
        other.shootdown = Some((shootdown.clone(), 1));
        state.system.regs[sctlr_row] |= sctlr::M;
        let mut cpu = Cpu::new(FlatMemory::new(BASE, data), state);
        cpu.set_jit(way == Way::Compiled).expect("a code region");
        cpu.shootdown = Some((shootdown, 0));
        let mut machine = Self {
            host,
            cpu,
            other,
            way,
            next_table: TABLES,
            roots: [0; 3],
        };
        machine.roots = std::array::from_fn(|_| machine.table());
        for root in [machine.roots[0], machine.roots[1]] {
            machine.map(root, CODE, 14, CODE | AF | USER | READ_ONLY | 3);
            machine.map(root, VECTORS, 14, VECTORS | AF | READ_ONLY | 3);
        }
        machine.cpu.state.system.regs[ttbr1] = machine.roots[2];
        machine.space(0);
        machine
    }

    fn table(&mut self) -> u64 {
        self.next_table += PAGE;
        assert!(self.next_table <= DATA, "the tables are full");
        self.next_table - PAGE
    }

    fn word(&mut self, at: u64) -> u64 {
        let mut bytes = [0; 8];
        self.cpu.memory.read(at, &mut bytes).unwrap();
        u64::from_le_bytes(bytes)
    }

    fn put(&mut self, at: u64, value: u64) {
        self.cpu.memory.write(at, &value.to_le_bytes()).unwrap();
    }

    /// Put `descriptor` where the entries map `1 << shift` bytes.
    fn map(&mut self, root: u64, va: u64, shift: u32, descriptor: u64) {
        let mut table = root;
        let va = va & ((1 << 39) - 1);
        for at in [36, 25, 14] {
            let entry = table + (va >> at & 0x7ff) * 8;
            if at == shift {
                self.put(entry, descriptor);
                return;
            }
            table = self.word(entry) & 0xffff_ffff_c000;
            if table == 0 {
                table = self.table();
                self.put(entry, table | 3);
            }
        }
    }

    /// Run in the address space 0 or 1, with the ASID 1 or 2.
    fn space(&mut self, space: usize) {
        let row = self.host.regime().rows()[2];
        self.cpu.state.system.regs[row] = self.roots[space] | (space as u64 + 1) << 48;
        self.cpu.state.refresh();
    }

    fn go(&mut self, pc: u64, instructions: u64) {
        self.cpu.state.set_pc(pc);
        if self.way == Way::Steps {
            for _ in 0..instructions {
                self.cpu.step().unwrap();
            }
        } else {
            assert_eq!(self.cpu.run(instructions), Stop::Budget);
        }
    }

    /// The event `op` with its argument, on this CPU or on the other one.
    fn event(&mut self, op: u16, argument: u64, other: bool) {
        let at = EVENT_OPS.iter().position(|known| *known == op).unwrap();
        let pc = EVENTS + 0x10 * at as u64;
        if other {
            self.other.state.set_x(23, argument);
            self.other.state.set_pc(pc);
            assert_eq!(self.other.run(4), Stop::Budget);
        } else {
            self.cpu.state.set_x(23, argument);
            self.go(pc, 4);
        }
    }

    fn memory(&mut self) -> Vec<u8> {
        let mut bytes = vec![0; SIZE as usize];
        self.cpu.memory.read(BASE, &mut bytes).unwrap();
        bytes
    }
}

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 16
    }

    fn below(&mut self, limit: u64) -> u64 {
        self.next() % limit
    }

    fn one_in(&mut self, times: u64) -> bool {
        self.below(times) == 0
    }

    fn of<T: Copy>(&mut self, from: &[T]) -> T {
        from[self.below(from.len() as u64) as usize]
    }
}

/// A program of loads, stores, pairs, accesses as EL0, atomics and calls:
/// addresses in x0 to x7, data in x8 to x18, targets of calls in x24 to x27.
fn program(random: &mut Random) -> Vec<u32> {
    (0..12)
        .map(|_| {
            let rn = random.below(8) as u32;
            let rt = 8 + random.below(10) as u32;
            let at = rn << 5 | rt;
            match random.below(12) {
                0 | 1 => 0xf940_0000 | at,
                2 | 3 => 0xf900_0000 | at,
                4 => 0xa940_0000 | (rt + 1) << 10 | at & !1 | rt & 1,
                5 => 0xa900_0000 | (rt + 1) << 10 | at,
                // ldtr, sttr, ldrb, strb
                6 => 0xf840_0800 | at,
                7 => 0xf800_0800 | at,
                8 => 0x3940_0000 | at,
                9 => 0x3900_0000 | at,
                // ldadd
                10 => 0xf820_0000 | 19 << 16 | at,
                _ => asm::blr(24 + random.below(4) as u32),
            }
        })
        .collect()
}

/// A leaf for a page of the data. Under SPRR its index is none of those that
/// the program and the vectors have.
fn leaf(random: &mut Random, global: bool) -> u64 {
    let mut leaf = 3 | if random.one_in(12) { 0 } else { AF };
    if random.one_in(12) {
        return 0;
    }
    for (bit, times) in [(USER, 2), (READ_ONLY, 3), (DEVICE, 6), (PXN, 2), (UXN, 2)] {
        if random.one_in(times) {
            leaf |= bit;
        }
    }
    if leaf & READ_ONLY != 0 && leaf & (PXN | UXN) == 0 {
        leaf |= PXN;
    }
    leaf | if global { 0 } else { NOT_GLOBAL }
}

/// Programs under random mappings, rights, controls and events do in steps,
/// in the loop and in compiled code what they do on a CPU that keeps nothing
/// from one round to the next: the same registers with the faults in them,
/// the same system registers and the same memory.
fn as_with_nothing_kept(host: Host, seed: u64, rounds: u32) {
    let mut random = Random(seed);
    let programs: Vec<_> = (0..40).map(|_| program(&mut random)).collect();
    let ways = [Way::Fresh, Way::Steps, Way::Loop, Way::Compiled];
    let mut machines = ways.map(|way| Machine::new(way, host, &programs));
    // The permission registers that a round takes one of: more than the
    // table has numbers for. The indexes 8 and 12 stay readable and
    // executable at both levels, for the vectors and the program.
    let fixed = 0xf << 32 | 0xf << 48;
    let perms: Vec<[u64; 2]> = (0..12)
        .map(|_| {
            [(); 2].map(|()| (random.next() << 32 ^ random.next()) & !fixed | 5 << 32 | 5 << 48)
        })
        .collect();
    let mut valid = [[false; SLOTS as usize]; 3];
    let mut space = 0;
    for round in 0..rounds {
        if host.apple() && random.one_in(3) {
            // The first ones come back more often than the last ones.
            let limit = 1 + random.below(perms.len() as u64);
            let mut perm = perms[random.below(limit) as usize];
            // A write of the guest changes one field, most of the time.
            if random.one_in(2) {
                let field = 4 * random.of(&[0u64, 1, 2, 3, 4, 5, 6, 7, 13, 14, 15]);
                perm[random.below(2) as usize] ^= random.below(16) << field;
            }
            for machine in &mut machines {
                for (register, value) in host.perms().into_iter().zip(perm) {
                    machine.cpu.state.gxf.perm[register] = value;
                }
            }
        }
        if random.one_in(6) {
            let mair = random.of(&[0x04ff, 0xffff, 0x4404]);
            for machine in &mut machines {
                machine.cpu.state.system.regs[host.regime().rows()[4]] = mair;
            }
        }
        if random.one_in(4) {
            space = random.below(2) as usize;
        }
        for machine in &mut machines {
            machine.space(space);
        }
        // New mappings, and what the guest must do after them.
        for _ in 0..random.below(3) {
            let slot = random.below(SLOTS);
            let half = random.below(3) as usize;
            let (va, global) = match half {
                2 => (UPPER + slot * PAGE, random.one_in(2)),
                _ => (LOWER + slot * PAGE, false),
            };
            let new = match leaf(&mut random, global) {
                0 => 0,
                leaf => leaf | (DATA + random.below(16) * PAGE),
            };
            let was =
                std::mem::replace(&mut valid[half][slot as usize], new & (AF | 3) == (AF | 3));
            let asid = half as u64 + 1;
            let other = random.one_in(3);
            let mut events = vec![
                (VMALLE1, 0),
                (VAAE1, page(va, 0)),
                (RVAAE1, range(va, 0, 0, 0)),
                (RVAAE1, range(va & !0x1f_ffff, 1, random.below(8), 0)),
            ];
            if half < 2 {
                events.extend([
                    (VAE1, page(va, asid)),
                    (VAE1, page(va, asid)),
                    (ASIDE1, asid << 48),
                    (RVAE1, range(va, 0, 0, asid)),
                    (RVAE1, range(va & !0x1f_ffff, 1, random.below(8), asid)),
                ]);
            }
            let (op, argument) = random.of(&events);
            // The operation that every CPU hears is 0x20 before the other.
            let op = if other || random.one_in(2) {
                op - 0x20
            } else {
                op
            };
            for machine in &mut machines {
                machine.map(machine.roots[half], va, 14, new);
                // What was no mapping needs no invalidation.
                if was {
                    assert!(machine.cpu.state.set_cpsr(host.kernel()));
                    machine.event(op, argument, other);
                }
            }
        }
        // A block, whose entries a `TLBI` of any address in it drops.
        if random.one_in(10) || round == 0 {
            let half = random.below(2) as usize;
            let block = leaf(&mut random, false);
            let new = if block == 0 { 0 } else { block & !2 | BASE };
            let at = BLOCK + random.below(1 << 11) * PAGE;
            for machine in &mut machines {
                machine.map(machine.roots[half], BLOCK, 25, new);
                assert!(machine.cpu.state.set_cpsr(host.kernel()));
                machine.event(VAE1, page(at, half as u64 + 1), false);
            }
        }
        let user = random.one_in(4);
        let pan = !user && random.one_in(4);
        let guarded = host.apple() && !user && random.one_in(2);
        let mut place = |call: bool| {
            let at = random.below(4) * 0x1000;
            let at = at
                + match (call, random.below(12)) {
                    (true, _) => 0x800,
                    (false, 0) => random.below(0x700),
                    // Across a page of 4K, or of 16K.
                    (false, 1) => 0xffc,
                    (false, _) => random.below(0xe0) * 8,
                };
            match random.below(8) {
                0 => BLOCK + (DATA - BASE) + random.below(15) * PAGE + at,
                1..=4 => LOWER + random.below(SLOTS - 1) * PAGE + at,
                _ => UPPER + random.below(SLOTS - 1) * PAGE + at,
            }
        };
        let places: [u64; 12] = std::array::from_fn(|n| place(n >= 8));
        let which = random.below(programs.len() as u64);
        let mut results = Vec::new();
        for machine in &mut machines {
            let state = &mut machine.cpu.state;
            assert!(
                state.set_cpsr(if user { 0x3c0 } else { host.kernel() } | u32::from(pan) << 22)
            );
            state.gxf.guarded = guarded;
            state.refresh();
            for (n, place) in places.iter().enumerate() {
                state.set_x(if n < 8 { n } else { 16 + n }, *place);
            }
            if machine.way == Way::Fresh {
                let state = machine.cpu.state.clone();
                machine.cpu.replace_state(state);
            }
            machine.go(CODE + 0x80 * which, 220);
            machine.cpu.state.gxf.guarded = false;
            assert!(machine.cpu.state.set_cpsr(host.kernel()));
            let state = &machine.cpu.state;
            results.push((state.slots, state.system.regs, state.gxf));
        }
        let memory = machines[0].memory();
        for (n, way) in ways.iter().enumerate().skip(1) {
            let case = format!("{host:?}, seed {seed:#x}, round {round}, {way:?}");
            assert!(results[n] == results[0], "{case}: the registers");
            assert!(machines[n].memory() == memory, "{case}: the memory");
        }
    }
}

#[test]
fn random_mappings_and_events_do_what_a_cpu_that_keeps_nothing_does() {
    for seed in [0x3836_0001, 0x3836_0002, 0x3836_0003] {
        as_with_nothing_kept(Host::V85, seed, 1500);
    }
}

#[test]
fn random_permission_registers_do_what_a_cpu_that_keeps_nothing_does() {
    for seed in [0x3836_0011, 0x3836_0012, 0x3836_0013] {
        as_with_nothing_kept(Host::AppleEl1, seed, 1500);
    }
}

#[test]
fn random_permission_registers_at_el2_do_what_a_cpu_that_keeps_nothing_does() {
    for seed in [0x3836_0021, 0x3836_0022, 0x3836_0023] {
        as_with_nothing_kept(Host::AppleEl2, seed, 1500);
    }
}

/// A machine whose page `LOWER` is mapped to the first page of the data, and
/// has been read. Then the guest maps it to the second one and tells nobody.
/// The program is one load from x0 into x8.
fn remapped(way: Way) -> Machine {
    let mut machine = Machine::new(way, Host::V85, &[vec![0xf940_0008]]);
    let leaf = AF | NOT_GLOBAL | 3;
    machine.map(machine.roots[0], LOWER, 14, DATA | leaf);
    machine.put(DATA, 1);
    machine.put(DATA + PAGE, 2);
    machine.cpu.state.set_x(0, LOWER);
    machine.go(CODE, 2);
    machine.map(machine.roots[0], LOWER, 14, (DATA + PAGE) | leaf);
    // The entry answers, for the old mapping.
    machine.go(CODE, 2);
    assert_eq!(machine.cpu.state.x(8), 1);
    assert_eq!(held(&mut machine), [true, way == Way::Compiled]);
    machine
}

/// Whether the TLB and the fast TLB have the page at `LOWER`.
fn held(machine: &mut Machine) -> [bool; 2] {
    let mmu = machine.cpu.mmu();
    let fast = mmu.fast();
    [
        mmu.entry(LOWER).is_some(),
        fast.is_some_and(|fast| fast.lookup(1, false, LOWER, 8).is_some()),
    ]
}

/// Each event that must drop an entry: the entry answers before it, as the
/// old mapping, and not after it. The others leave it.
#[test]
fn an_entry_does_not_answer_after_an_event_that_drops_it() {
    let next = LOWER + PAGE;
    let events: &[(u16, u64, bool)] = &[
        (VMALLE1, 0, true),
        (VAE1, page(LOWER + 0x3000, 1), true),
        (VAE1, page(LOWER, 2), false),
        (VAE1, page(next, 1), false),
        (VAAE1, page(LOWER, 0), true),
        (VAAE1, page(next, 0), false),
        (ASIDE1, 1 << 48, true),
        (ASIDE1, 2 << 48, false),
        (RVAE1, range(LOWER, 0, 0, 1), true),
        (RVAE1, range(LOWER, 0, 0, 2), false),
        (RVAAE1, range(LOWER - PAGE, 0, 0, 0), true),
        (RVAAE1, range(next, 0, 0, 0), false),
        // Long ranges, which take the entries of every ASID.
        (RVAAE1, range(LOWER & !0x1f_ffff, 1, 3, 0), true),
        (RVAE1, range(LOWER, 2, 1, 1), true),
        (RVAAE1, range(LOWER + 64 * PAGE, 1, 3, 0), false),
        (RVAE1, range(LOWER, 2, 1, 2), true),
    ];
    for way in [Way::Steps, Way::Loop, Way::Compiled] {
        for &(op, argument, drops) in events {
            for (op, other) in [(op, false), (op - 0x20, false), (op - 0x20, true)] {
                let case = format!("{way:?}, {op:#x} {argument:#x}, another CPU: {other}");
                let mut machine = remapped(way);
                machine.event(op, argument, other);
                // A CPU takes the mail of another one when it runs.
                machine.go(EVENTS + 0xc, 2);
                // The fast TLB does not look at the ASID of a page.
                let other_space = argument >> 48 == 2 && op & 0x1f != ASIDE1IS & 0x1f;
                let fast = !drops && !other_space && way == Way::Compiled;
                let left = [!drops, fast];
                assert_eq!(held(&mut machine), left, "{case}");
                machine.go(CODE, 2);
                let value = if drops { 2 } else { 1 };
                assert_eq!(machine.cpu.state.x(8), value, "{case}");
            }
        }
    }
}

/// What drops every entry beside the `TLBI`s: the MMU off and on, other host
/// pages and a new state.
#[test]
fn the_mmu_off_and_a_new_state_drop_every_entry() {
    type Event = fn(&mut Machine);
    let events: [(&str, Event); 4] = [
        ("the MMU off and on", |machine| {
            for _ in 0..2 {
                machine.cpu.state.system.regs[reg::SCTLR_EL1] ^= sctlr::M;
                machine.cpu.state.refresh();
                let state = machine.cpu.state.clone();
                machine.cpu.mmu().sync(&state);
            }
        }),
        ("a flush", |machine| machine.cpu.mmu().flush()),
        ("a TLBI of the regime", |machine| {
            machine.cpu.mmu().flush_regime(Regime::El10)
        }),
        ("a new state", |machine| {
            let state = machine.cpu.state.clone();
            machine.cpu.replace_state(state);
        }),
    ];
    for way in [Way::Steps, Way::Loop, Way::Compiled] {
        for (name, event) in events {
            let mut machine = remapped(way);
            event(&mut machine);
            assert_eq!(held(&mut machine), [false; 2], "{way:?}: {name}");
            machine.go(CODE, 2);
            assert_eq!(machine.cpu.state.x(8), 2, "{way:?}: {name}");
        }
    }
}

/// The entries are of the regime that runs: the other one finds none of them,
/// though its controls may be the same, and an invalidation of the other
/// regime leaves them.
#[test]
fn another_regime_finds_none_of_the_entries() {
    let mut machine = Machine::new(Way::Loop, Host::AppleEl2, &[vec![]]);
    machine.map(machine.roots[0], LOWER, 14, DATA | AF | NOT_GLOBAL | 3);
    let mut state = machine.cpu.state.clone();
    let (el1, el2) = (Regime::El10.rows(), Regime::El20.rows());
    for (row, from) in el1.into_iter().zip(el2) {
        state.system.regs[row] = state.system.regs[from];
    }
    let held = |mmu: &Mmu| mmu.entry(LOWER).is_some();
    let mut mmu = Mmu::new(&state);
    mmu.sync_memory(&machine.cpu.memory);
    mmu.page(&mut machine.cpu.memory, LOWER, Kind::Read)
        .unwrap();
    assert_eq!((mmu.regime(), held(&mmu)), (Regime::El20, true));
    mmu.flush_regime(Regime::El10);
    mmu.flush_asid(Regime::El10, 1);
    mmu.flush_page(Regime::El10, page(LOWER, 1), Some(1));
    assert!(held(&mmu));
    // A guest at EL1 under the host.
    state.system.regs[reg::HCR_EL2] &= !sysreg::HCR_TGE;
    assert!(state.set_cpsr(0x3c5));
    mmu.sync(&state);
    assert_eq!((mmu.regime(), held(&mmu)), (Regime::El10, false));
    let read = |mmu: &mut Mmu, machine: &mut Machine| {
        let page = mmu.page(&mut machine.cpu.memory, LOWER, Kind::Read);
        assert_eq!(page.unwrap().page, DATA);
    };
    read(&mut mmu, &mut machine);
    assert!(held(&mmu));
}
