//! Chains of branches from page to page while the guest changes what a branch
//! depends on (macos-m1 card #3866): mappings, rights, permission registers,
//! the guarded state, address spaces and the code itself, each with the
//! invalidation that it needs, by the CPU that runs or by the other one. The
//! interpreter, the loop and compiled code, of one CPU or shared by both, must
//! do what a CPU does that keeps nothing.

use super::*;
use crate::{gxf, sysreg};

/// The page that each chain starts and ends in, and that has the events.
const START: u64 = BASE;
const STOP: u64 = START + 0x40;
const STORE: u64 = START + 0x80;
const REMAP: u64 = START + 0x200;
const EVENTS: u64 = START + 0x100;
const VECTORS: u64 = BASE + 0x1000;
const GUARDED_VECTORS: u64 = VECTORS + 0x800;
/// Where `genter` goes.
const ENTERED: u64 = START + 0xc0;
const LISTS: u64 = BASE + 0x2000;
const TABLES: u64 = BASE + 0x4000;
const CODE: u64 = BASE + 0x1_0000;
const CODE_PAGES: u64 = 16;
const PAGE: u64 = 0x1000;
const LOWER: u64 = 0x20_0000_0000;
const UPPER: u64 = 0xffff_ff80_0020_0000;
/// The pages at `LOWER` and at `UPPER`, so far from each other that the PCs of
/// one offset take the same set of the jump cache in one address space.
const SLOTS: u64 = 5;
const STEP: u64 = 4 * jit::JUMP_SETS as u64;
/// The functions of a page, and the bytes of one.
const FUNCTIONS: u64 = 12;
const FUNCTION: u64 = 0x80;
/// The instructions of one run.
const STRIDE: u64 = 400;
/// The calls of one chain.
const CALLS: u64 = 60;

const AF: u64 = 1 << 10;
const USER: u64 = 1 << 6;
const READ_ONLY: u64 = 1 << 7;
const NOT_GLOBAL: u64 = 1 << 11;
const PXN: u64 = 1 << 53;
const UXN: u64 = 1 << 54;
const DSB_ISH: u32 = 0xd503_3b9f;
const STAY: u32 = 0x1400_0000;

const VMALLE1IS: u16 = 0x0418;
const VAE1IS: u16 = 0x0419;
const ASIDE1IS: u16 = 0x041a;
const VAAE1IS: u16 = 0x041b;
const RVAAE1IS: u16 = 0x0413;
const EVENT_OPS: [u16; 5] = [VMALLE1IS, VAE1IS, ASIDE1IS, VAAE1IS, RVAAE1IS];

/// `ldr x9, [x1], #8`, and its bit 0 away.
const NEXT: [u32; 2] = [0xf840_8429, 0x927f_f929];

/// `x0 = ror(x0 ^ rm, 7)`.
fn mix(rm: u32) -> [u32; 2] {
    [asm::eor(0, 0, rm), 0x93c0_1c00]
}

/// What the function `n` of the code page `page` runs: it takes its number
/// into x0, does what its kind does, and goes on to the next place of the list.
fn function(page: u64, n: u64) -> Vec<u32> {
    let mut words = vec![asm::movz(15, (page << 8 | n) as u16, 0)];
    words.extend(mix(15));
    let go_on = |words: &mut Vec<u32>, last: u32| {
        words.extend(NEXT);
        words.push(last);
    };
    let toggle = |words: &mut Vec<u32>, value: u32, with: u32| {
        words.extend([asm::ISB, asm::eor(value, value, with)]);
    };
    match n {
        0 => go_on(&mut words, asm::blr(9)),
        1 => {
            words.extend(NEXT);
            words.extend([asm::orr(30, 31, 9), asm::RET]);
        }
        2 => words.push(asm::svc(0)),
        3 => {
            words.extend(NEXT);
            words.extend([asm::msr(asm::reg::ELR_EL1, 9), asm::ERET]);
        }
        // Other rights, the other address space.
        4 => {
            words.push(asm::msr(gxf::SPRR_PERM_EL1, 20));
            toggle(&mut words, 20, 21);
            go_on(&mut words, asm::br(9));
        }
        5 => {
            words.push(asm::msr(asm::reg::TTBR0_EL1, 22));
            toggle(&mut words, 22, 23);
            go_on(&mut words, asm::br(9));
        }
        // Another mapping, from a page that keeps its own: a CPU may walk for
        // its next instruction between the store and the invalidation.
        6 => words.push(asm::br(29)),
        // str w12, [x13]: an instruction.
        7 => {
            words.extend([0xb900_01ac, DSB_ISH]);
            toggle(&mut words, 12, 14);
            go_on(&mut words, asm::br(9));
        }
        8 => {
            words.push(gxf::GENTER);
            go_on(&mut words, asm::br(9));
        }
        9 => {
            words.extend(NEXT);
            words.extend([asm::msr(gxf::ELR_GL1, 9), gxf::GEXIT]);
        }
        // The same function of the next page.
        10 => words.push(asm::b((STEP / 4) as i32 - 3)),
        _ => go_on(&mut words, asm::br(9)),
    }
    assert!(words.len() as u64 * 4 <= FUNCTION);
    words
}

/// An exception: x0 takes in what it was, and the next place of the list goes
/// on, at the level of the exception when its bit 0 is set.
fn handler(registers: [u16; 3]) -> Vec<u32> {
    let mut words = Vec::new();
    for register in registers {
        words.push(asm::mrs(15, register));
        words.extend(mix(15));
    }
    words.extend([
        NEXT[0],
        // tbz x9, #0, +3
        0x3600_0000 | 3 << 5 | 9,
        NEXT[1],
        asm::br(9),
        asm::msr(registers[2], 9),
        asm::ERET,
    ]);
    assert!(words.len() <= 32);
    words
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    /// One instruction at a time, with nothing kept from before.
    Fresh,
    Steps,
    Loop,
    Compiled,
    Shared,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Host {
    V85,
    AppleEl1,
    AppleEl2,
}

impl Host {
    fn el2(self) -> bool {
        self == Host::AppleEl2
    }
}

struct Guest {
    way: Way,
    host: Host,
    machine: Machine,
    cpus: [Cpu<Common>; 2],
    /// The first tables of the two lower halves and of the upper one, and
    /// their last ones, which map the pages.
    roots: [u64; 3],
    leaves: [u64; 3],
}

/// The indexes of the pages that always have the same rights: the tables, the
/// lists and the code as data, the vectors, and the start.
const FIXED: [(usize, u64, u64); 4] = [(3, 0, 0xf), (7, 0xf, 0xf), (8, 5, 5), (12, 5, 5)];

impl Guest {
    fn new(way: Way, host: Host) -> Self {
        let machine = Machine::new(2, &[]);
        let mut memory = machine.memory.handle();
        let mut put = |at: u64, words: &[u32]| memory.write(at, &asm::bytes(words)).unwrap();
        put(START, &[NEXT[0], NEXT[1], asm::br(9)]);
        put(STOP, &[STAY]);
        put(STORE, &[0xb900_01ac, DSB_ISH, asm::ISB, STAY]);
        put(ENTERED, &[NEXT[0], NEXT[1], asm::br(9)]);
        // str x25, [x26], and the invalidation.
        let mut remap = vec![
            0xf900_0359,
            DSB_ISH,
            asm::sys(VAAE1IS, 27),
            DSB_ISH,
            asm::ISB,
        ];
        remap.extend([asm::eor(25, 25, 28), NEXT[0], NEXT[1], asm::br(9)]);
        put(REMAP, &remap);
        for (n, op) in EVENT_OPS.iter().enumerate() {
            let event = [DSB_ISH, asm::sys(*op, 27), DSB_ISH, asm::ISB, STAY];
            put(EVENTS + 0x20 * n as u64, &event);
        }
        let plain = handler([asm::reg::ESR_EL1, asm::reg::FAR_EL1, asm::reg::ELR_EL1]);
        let guarded = handler([gxf::ESR_GL1, gxf::FAR_GL1, gxf::ELR_GL1]);
        for entry in 0..16 {
            put(VECTORS + 0x80 * entry, &plain);
            put(GUARDED_VECTORS + 0x80 * entry, &guarded);
        }
        for page in 0..CODE_PAGES {
            for n in 0..FUNCTIONS {
                put(CODE + page * PAGE + n * FUNCTION, &function(page, n));
            }
        }
        // The tables: what is mapped to itself is the same in both lower
        // halves, and global.
        let table = |n: u64| TABLES + n * PAGE;
        let mut put = |at: u64, value: u64| memory.write(at, &value.to_le_bytes()).unwrap();
        for half in 0..2 {
            put(table(half) + 8, table(2) | 3);
            put(table(half) + (LOWER >> 30) * 8, table(4 + half) | 3);
            put(table(4 + half), table(6 + half) | 3);
        }
        put(table(2), table(3) | 3);
        for page in 0..SIZE as u64 / PAGE {
            let at = BASE + page * PAGE;
            let rights = match at {
                START => USER | READ_ONLY,
                VECTORS => READ_ONLY,
                TABLES..CODE => PXN | UXN,
                _ => USER | PXN | UXN,
            };
            put(table(3) + page * 8, at | rights | AF | 3);
        }
        put(table(8), table(9) | 3);
        put(table(9) + 8, table(10) | 3);

        let mut state = match host {
            Host::V85 => State::reset_as(START, &sysreg::V8_5),
            Host::AppleEl1 => State::reset_as(START, &sysreg::APPLE_M1_ICESTORM),
            Host::AppleEl2 => State::reset_at_el2(START, &sysreg::APPLE_M1_ICESTORM),
        };
        let regs = &mut state.system.regs;
        regs[reg::VBAR_EL1] = VECTORS;
        if host.el2() {
            regs[reg::VBAR_EL2] = VECTORS;
            regs[reg::HCR_EL2] = sysreg::HCR_RW | sysreg::HCR_E2H | sysreg::HCR_TGE;
        }
        let regime = if host.el2() {
            crate::mmu::Regime::El20
        } else {
            crate::mmu::Regime::El10
        };
        let [sctlr_row, tcr, ttbr0, ttbr1, mair] = regime.rows();
        regs[tcr] = 25 | 25 << 16 | 2 << 30 | 2 << 32 | 1 << 36;
        regs[mair] = 0xff;
        regs[ttbr0] = table(0) | 1 << 48;
        regs[ttbr1] = table(8);
        regs[sctlr_row] |= sctlr::M | sctlr::SPAN;
        if host != Host::V85 {
            state.gxf.sprr_config = gxf::config::EN;
            state.gxf.gxf_config = gxf::GXF_EN;
            state.gxf.enter = [ENTERED; 2];
            let fixed = |kernel: bool| {
                let fields = FIXED.iter();
                fields
                    .map(|at| [at.1, at.2][usize::from(kernel)] << (4 * at.0))
                    .sum()
            };
            state.gxf.perm = [false, true, false, true].map(fixed);
            for bank in &mut state.gxf.banks {
                bank.vbar = GUARDED_VECTORS;
            }
        }
        state.refresh();
        let cpus = std::array::from_fn(|id| match way {
            Way::Shared => machine.cpu_of(id, state.clone()),
            _ => {
                let mut cpu = machine.private_cpu(id, state.clone());
                if way != Way::Compiled {
                    cpu.set_jit(false).unwrap();
                }
                cpu
            }
        });
        Self {
            way,
            host,
            machine,
            cpus,
            roots: [table(0), table(1), table(8)],
            leaves: [table(6), table(7), table(10)],
        }
    }

    /// Run the CPU `id` from `pc` until it stays.
    fn go(&mut self, id: usize, pc: u64) {
        let cpu = &mut self.cpus[id];
        cpu.state.set_pc(pc);
        let stay =
            |pc: u64| pc == STOP || pc == STORE + 12 || pc > EVENTS && (pc - EVENTS) % 0x20 == 0x10;
        for _ in 0..100 {
            if matches!(self.way, Way::Steps | Way::Fresh) {
                for _ in 0..STRIDE {
                    cpu.step().unwrap();
                }
            } else {
                assert_eq!(cpu.run(STRIDE), Stop::Budget);
            }
            if stay(cpu.state.pc()) {
                return;
            }
        }
        panic!("{:?} does not end: {:#x}", self.way, cpu.state.pc());
    }

    /// Set the level of the CPU `id`.
    fn level(&mut self, id: usize, user: bool, guarded: bool) {
        let kernel = if self.host.el2() { 0x3c9 } else { 0x3c5 };
        let state = &mut self.cpus[id].state;
        assert!(state.set_cpsr(if user { 0x3c0 } else { kernel }));
        state.gxf.guarded = guarded;
        state.refresh();
    }

    /// The `TLBI` `op` with its argument, on the CPU `id`.
    fn event(&mut self, id: usize, op: u16, argument: u64) {
        let at = EVENT_OPS.iter().position(|known| *known == op).unwrap();
        self.level(id, false, false);
        self.cpus[id].state.set_x(27, argument);
        self.go(id, EVENTS + 0x20 * at as u64);
    }

    fn put(&mut self, at: u64, value: u64) {
        let mut memory = self.machine.memory.handle();
        memory.write(at, &value.to_le_bytes()).unwrap();
    }

    fn word(&self, at: u64) -> u64 {
        let mut bytes = [0; 8];
        self.machine.memory.handle().read(at, &mut bytes).unwrap();
        u64::from_le_bytes(bytes)
    }

    fn memory(&self) -> Vec<u8> {
        let mut bytes = vec![0; SIZE];
        self.machine.memory.handle().read(BASE, &mut bytes).unwrap();
        bytes
    }

    /// The register row of TTBR0, and the rows of the permission registers of
    /// EL0 and of the kernel.
    fn rows(&self) -> (usize, [usize; 2]) {
        if self.host.el2() {
            (reg::TTBR0_EL2, [gxf::perm::EL20, gxf::perm::EL2])
        } else {
            (reg::TTBR0_EL1, [gxf::perm::EL0, gxf::perm::EL1])
        }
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

    /// A page of code for a leaf: most of them may be executed, `user_only` by
    /// EL0 alone.
    fn leaf(&mut self, global: bool, user_only: bool) -> u64 {
        if self.one_in(12) {
            return 0;
        }
        let user_only = if user_only { PXN } else { 0 };
        let rights = match self.below(8) {
            0 => READ_ONLY | PXN,
            1 => USER | READ_ONLY | UXN,
            2 => USER | READ_ONLY | PXN,
            3 => USER,
            4 => 0,
            5 => READ_ONLY,
            _ => USER | READ_ONLY,
        };
        let page = CODE + self.below(CODE_PAGES) * PAGE;
        page | rights | user_only | AF | 3 | if global { 0 } else { NOT_GLOBAL }
    }

    /// The permission registers of EL0 and of the kernel.
    /// `apart`: the kernel executes no page with PXN.
    fn rights(&mut self, apart: bool) -> [u64; 2] {
        let mut rights = [0u64; 2];
        for index in 0..16 {
            let fixed = FIXED.iter().find(|fixed| fixed.0 == index);
            for (level, rights) in rights.iter_mut().enumerate() {
                let field = match fixed {
                    Some(fixed) => [fixed.1, fixed.2][level],
                    None if apart && level == 1 && index & 1 != 0 => 2,
                    None => self.of(&[5, 5, 5, 1, 9, 7, 2, 3, 0, 6]),
                };
                *rights |= field << (4 * index);
            }
        }
        rights
    }
}

/// What the compiled ways did in one test, so that it says something.
#[derive(Debug, Default)]
struct Did {
    hits: u64,
    taken_back: u64,
    dropped: u64,
    emptied: u64,
    spaces: u64,
}

/// Chains of `CALLS` branches under random changes. Of the pages of the upper
/// half one in `local` is not global. `None`: each one is, and the kernel
/// executes none of the lower halves, so that its code has one tag of the jump
/// cache for both ASIDs all the time.
fn as_with_nothing_kept(host: Host, seed: u64, rounds: u32, local: Option<u64>) -> Did {
    let apart = local.is_none();
    let mut random = Random(seed);
    let ways = [
        Way::Fresh,
        Way::Steps,
        Way::Loop,
        Way::Compiled,
        Way::Shared,
    ];
    let mut guests = ways.map(|way| Guest::new(way, host));
    let sets: Vec<[u64; 2]> = (0..12).map(|_| random.rights(apart)).collect();
    // The ASID of each lower half.
    let mut asids = [1u64, 2];
    for round in 0..rounds {
        let id = usize::from(random.one_in(4));
        let other = random.below(2) as usize;
        for _ in 0..if round == 0 { 30 } else { random.below(3) } {
            let slot = random.below(SLOTS);
            let at = slot * (STEP / PAGE) * 8;
            let (halves, va, global) = match random.below(5) {
                // One global page in both lower halves.
                0 if random.one_in(2) => (vec![0, 1], LOWER, true),
                half @ 0..=2 => (vec![half as usize % 2], LOWER, false),
                _ => (
                    vec![2],
                    UPPER,
                    !local.is_some_and(|local| random.one_in(local)),
                ),
            };
            let va = va + slot * STEP;
            // A global page goes from both halves before another comes.
            let was = guests[0].word(guests[0].leaves[halves[0]] + at);
            let both = halves.len() == 2 || halves[0] < 2 && was != 0 && was & NOT_GLOBAL == 0;
            let halves = if both { vec![0, 1] } else { halves };
            // One page for both, or one for each.
            let mut leaf = || random.leaf(global, apart && halves[0] < 2);
            let first = leaf();
            let second = if global { first } else { leaf() };
            let page = va >> 12 & ((1 << 44) - 1);
            let (op, argument) = match random.below(6) {
                0 => (VMALLE1IS, 0),
                1 => (
                    RVAAE1IS,
                    1 << 46 | random.below(4) << 39 | va >> 12 & ((1 << 37) - 1),
                ),
                2 if halves.len() == 1 && halves[0] < 2 && was & NOT_GLOBAL != 0 => {
                    (ASIDE1IS, asids[halves[0]] << 48)
                }
                3 | 4 if halves.len() == 1 && halves[0] < 2 => {
                    (VAE1IS, asids[halves[0]] << 48 | page)
                }
                _ => (VAAE1IS, page),
            };
            for guest in &mut guests {
                for (&half, new) in halves.iter().zip([first, second]) {
                    guest.put(guest.leaves[half] + at, new);
                }
                guest.event(other, op, argument);
            }
        }
        // The ASIDs change places: each one is for the other tables now.
        if random.one_in(8) {
            asids.swap(0, 1);
            for guest in &mut guests {
                for asid in asids {
                    guest.event(other, ASIDE1IS, asid << 48);
                }
            }
        }
        // Another CPU writes an instruction: another number in x0.
        let instruction = |random: &mut Random| {
            let at = random.below(CODE_PAGES) * PAGE + random.below(FUNCTIONS) * FUNCTION;
            let number = random.below(1 << 16) as u16;
            (CODE + at, u64::from(asm::movz(15, number, 0)))
        };
        if random.one_in(3) {
            let (at, word) = instruction(&mut random);
            for guest in &mut guests {
                guest.level(other, false, false);
                guest.cpus[other].state.set_x(12, word);
                guest.cpus[other].state.set_x(13, at);
                guest.go(other, STORE);
            }
        }

        let user = random.one_in(2);
        let guarded = host != Host::V85 && !user && random.one_in(3);
        let half = random.below(2) as usize;
        // The first sets come back more often than the last ones.
        let mut set = || {
            let limit = 1 + random.below(sets.len() as u64);
            sets[random.below(limit) as usize]
        };
        let (rights, then) = (set(), set()[1]);
        let list: Vec<u64> = (0..CALLS)
            .map(|_| {
                let to = random.of(&[LOWER, UPPER]) + random.below(SLOTS) * STEP;
                // Few places, so that they come again.
                let n = if random.one_in(3) {
                    random.below(FUNCTIONS)
                } else {
                    random.of(&[0, 1, 11])
                };
                to + n * FUNCTION + random.below(2)
            })
            .collect();
        let list: Vec<u64> = (0..CALLS as usize)
            .map(|at| list[if at > 20 { at % 20 } else { at }])
            .collect();
        // What function 6 writes, and its page.
        let (slot, global) = (
            random.below(SLOTS),
            !local.is_some_and(|local| random.one_in(local)),
        );
        let leaf = random.leaf(global, false);
        let (word, word_at) = {
            let (at, word) = instruction(&mut random);
            (word, at)
        };
        let mut results = Vec::new();
        for guest in &mut guests {
            guest.level(id, user, guarded);
            for (n, place) in list.iter().chain(&[STOP; 8]).enumerate() {
                guest.put(LISTS + id as u64 * 0x800 + n as u64 * 8, *place);
            }
            let (ttbr, perms) = guest.rows();
            let space = |half: usize| guest.roots[half] | asids[half] << 48;
            let entry = guest.leaves[2] + slot * (STEP / PAGE) * 8;
            let mut old = [0; 8];
            guest.machine.memory.handle().read(entry, &mut old).unwrap();
            let old = u64::from_le_bytes(old);
            let was = {
                let mut bytes = [0; 4];
                guest
                    .machine
                    .memory
                    .handle()
                    .read(word_at, &mut bytes)
                    .unwrap();
                u64::from(u32::from_le_bytes(bytes))
            };
            let state = &mut guest.cpus[id].state;
            state.system.regs[ttbr] = space(half);
            if host != Host::V85 {
                for (row, value) in perms.into_iter().zip(rights) {
                    state.gxf.perm[row] = value;
                }
            }
            for (register, value) in [
                (1, LISTS + id as u64 * 0x800),
                (12, word),
                (13, word_at),
                (14, word ^ was),
                (20, then),
                (21, then ^ rights[1]),
                (22, space(1 - half)),
                (23, space(0) ^ space(1)),
                (25, leaf),
                (26, entry),
                (27, (UPPER + slot * STEP) >> 12 & ((1 << 44) - 1)),
                (28, leaf ^ old),
                (29, REMAP),
            ] {
                state.set_x(register, value);
            }
            state.refresh();
            if guest.way == Way::Fresh {
                let state = guest.cpus[id].state.clone();
                guest.cpus[id].replace_state(state);
            }
            guest.go(id, START);
            let state = &guest.cpus[id].state;
            results.push((state.slots, state.system.regs, state.gxf));
        }
        let memory = guests[0].memory();
        for (n, way) in ways.iter().enumerate().skip(1) {
            let case = format!("{host:?}, seed {seed:#x}, round {round}, CPU {id}, {way:?}");
            let same = |slot: &usize| results[n].0[*slot] == results[0].0[*slot];
            let differs = (0..results[0].0.len()).find(|slot| !same(slot));
            let values = differs.map(|slot| [0, n].map(|of| results[of].0[slot]));
            assert!(differs.is_none(), "{case}: slot {differs:?}, {values:x?}");
            assert!(results[n].1 == results[0].1, "{case}: the system registers");
            assert!(
                results[n].2 == results[0].2,
                "{case}: the guarded registers"
            );
            assert!(guests[n].memory() == memory, "{case}: the memory");
        }
    }
    let mut did = Did::default();
    for cpu in guests[3..].iter().flat_map(|guest| &guest.cpus) {
        let counts = cpu.jit_counts();
        did.hits += counts.jump_hits;
        did.taken_back += counts.shared.taken_back;
        did.dropped += counts.jump_drops.dropped;
        did.emptied += counts.clears;
        did.spaces += counts.jump_spaces;
    }
    did
}

/// Each part of the jump cache had work.
fn check(did: &Did) {
    println!("{did:?}");
    assert!(did.hits > 3_000 && did.dropped > 500, "{did:?}");
    assert!(did.taken_back > 500 && did.emptied > 100, "{did:?}");
    assert!(did.spaces > 1000, "{did:?}");
}

#[test]
fn branches_do_what_a_cpu_that_keeps_nothing_does() {
    check(&as_with_nothing_kept(Host::V85, 0x3866_0001, 700, None));
    check(&as_with_nothing_kept(Host::V85, 0x3866_0002, 700, Some(8)));
}

#[test]
fn branches_under_permission_registers_do_what_a_cpu_that_keeps_nothing_does() {
    check(&as_with_nothing_kept(
        Host::AppleEl1,
        0x3866_0011,
        700,
        None,
    ));
    check(&as_with_nothing_kept(
        Host::AppleEl1,
        0x3866_0012,
        700,
        Some(8),
    ));
}

#[test]
fn branches_at_el2_do_what_a_cpu_that_keeps_nothing_does() {
    check(&as_with_nothing_kept(
        Host::AppleEl2,
        0x3866_0021,
        700,
        None,
    ));
    check(&as_with_nothing_kept(
        Host::AppleEl2,
        0x3866_0022,
        700,
        Some(8),
    ));
}
