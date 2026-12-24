//! A `TLBI` that names a page, a range or an ASID drops from the jump cache
//! of the JIT what was fetched through its mappings, and nothing else (card
//! #2990). After it no branch of compiled code may reach the code of the old
//! mapping. Each program calls code through a mapping until its entry in the
//! jump cache is hit, changes the mapping, runs one `TLBI` and calls again.
//! Without the drop the last call runs the old code. Each also runs in the
//! interpreter, which must leave the same registers. Only the test of a loop
//! that another CPU ends compares none: its count of turns depends on time.

use std::sync::Arc;
use vmlab_hv_tcg::{FlatMemory, Memory};
use vmlab_hv_tcg_aarch64::exec::JitCounts;
use vmlab_hv_tcg_aarch64::oracle::asm;
use vmlab_hv_tcg_aarch64::shootdown::Shootdown;
use vmlab_hv_tcg_aarch64::sysreg::{self, V8_5, reg};
use vmlab_hv_tcg_aarch64::{Cpu, State, Stop};

const BASE: u64 = 0x4000_0000;
const SIZE: usize = 0x20_0000;
const CODE: u64 = BASE;
const VECTORS: u64 = BASE + 0x1_0000;
const ROOT: u64 = BASE + 0x2_0000;
const TABLES_END: u64 = BASE + 0x10_0000;
/// The code of the mapping before, the code of the one after, and code of a
/// page that nothing invalidates. Each on pages of 64K of its own.
const OLD: u64 = BASE + 0x10_0000;
const NEW: u64 = BASE + 0x12_0000;
const KEEP: u64 = BASE + 0x14_0000;
/// Where the tests map code: at the start of a block of 2 MiB.
const RUN: u64 = 0x40_0020_0000;
const KEPT: u64 = 0x40_0100_0000;
/// Where the code sits in its page. The jump cache has one place for all PCs
/// a multiple of 64 KiB apart in one address space, so the program, the code
/// that changes and the code that is kept each have places of their own: an
/// entry that another one replaced would pass a test that drops nothing.
const AT: u64 = 0x100;
const KEPT_AT: u64 = 0x200;

const AF: u64 = 1 << 10;
const READ_ONLY: u64 = 1 << 7;
const NOT_GLOBAL: u64 = 1 << 11;
const PXN: u64 = 1 << 53;
const LEAF: u64 = AF | READ_ONLY;
const HVC: u32 = 0xd400_0002;
const DSB_ISH: u32 = 0xd503_3b9f;
const STR_X3_X0: u32 = 0xf900_0003;
/// `add x1, x1, #n` and `add x6, x6, #1`.
const ADD_1: u32 = 0x9100_0421;
const ADD_5: u32 = 0x9100_1421;
const ADD_X6: u32 = 0x9100_04c6;

// The `TLBI` operations, as `SYS` names them.
const VAE1: u16 = 0x0439;
const ASIDE1: u16 = 0x043a;
const VAAE1: u16 = 0x043b;
const VALE1: u16 = 0x043d;
const RVAE1: u16 = 0x0431;
const RVAAE1: u16 = 0x0433;
const VAE1IS: u16 = 0x0419;
const VAAE1IS: u16 = 0x041b;
const RVAAE1IS: u16 = 0x0413;
const ASIDE1IS: u16 = 0x041a;

struct Machine {
    cpu: Cpu<FlatMemory>,
    granule: u32,
    next_table: u64,
}

impl Machine {
    /// Run to the next `HVC`.
    fn stop(&mut self) {
        let stop = self.cpu.run(5000);
        assert!(matches!(stop, Stop::Hypercall { .. }), "{stop:?}");
    }

    /// A CPU at EL1 with ASID 1 and 39 bits of address in pages of
    /// `1 << granule`, with `words` at `CODE`. An exception ends a run at the
    /// call that fills the vector table.
    fn new(granule: u32, words: &[u32], jit: bool) -> Self {
        let mut data = vec![0u8; SIZE];
        data[..words.len() * 4].copy_from_slice(&asm::bytes(words));
        for word in data[0x1_0000..0x1_1000].as_chunks_mut::<4>().0 {
            *word = HVC.to_le_bytes();
        }
        for (at, words) in [
            (OLD + AT, [ADD_1, asm::RET]),
            (NEW + AT, [ADD_5, asm::RET]),
            (KEEP + KEPT_AT, [ADD_X6, asm::RET]),
        ] {
            let at = (at - BASE) as usize;
            data[at..at + 8].copy_from_slice(&asm::bytes(&words));
        }
        let (tg0, tg1) = match granule {
            12 => (0, 2),
            14 => (2, 1),
            _ => (1, 3),
        };
        let mut state = State::reset_as(CODE, &V8_5);
        let regs = &mut state.system.regs;
        regs[reg::VBAR_EL1] = VECTORS;
        regs[reg::TTBR0_EL1] = ROOT | 1 << 48;
        regs[reg::TTBR1_EL1] = ROOT;
        regs[reg::TCR_EL1] = 25 | tg0 << 14 | 25 << 16 | tg1 << 30 | 2 << 32 | 1 << 36;
        regs[reg::MAIR_EL1] = 0x04ff;
        regs[reg::SCTLR_EL1] |= sysreg::sctlr::M;
        if granule == 16 {
            // The model has the 4K and the 16K granule. The core reads which
            // from the ID register, and the models of the Cortex-A have 64K.
            regs[sysreg::index("ID_AA64MMFR0_EL1")] = 0x0010_0022;
        }
        state.refresh();
        let mut cpu = Cpu::new(FlatMemory::new(BASE, data), state);
        cpu.set_jit(jit).expect("a code region");
        cpu.set_jit_counting(true);
        cpu.set_chaining(true).expect("a code region");
        let mut machine = Self {
            cpu,
            granule,
            next_table: ROOT + (1 << granule),
        };
        machine.map_program(ROOT);
        machine
    }

    /// Map the program, the vectors, the page that is kept and the tables.
    fn map_program(&mut self, root: u64) {
        self.map(root, CODE, CODE | LEAF);
        self.map(root, VECTORS, VECTORS | LEAF);
        self.map(root, KEPT, KEEP | LEAF);
        for at in (ROOT..TABLES_END).step_by(1 << self.granule) {
            self.map(root, at, at | AF | PXN);
        }
    }

    fn word(&mut self, address: u64) -> u64 {
        let mut bytes = [0u8; 8];
        self.cpu.memory.read(address, &mut bytes).unwrap();
        u64::from_le_bytes(bytes)
    }

    fn put(&mut self, address: u64, value: u64) {
        self.cpu
            .memory
            .write(address, &value.to_le_bytes())
            .unwrap();
    }

    fn table(&mut self) -> u64 {
        let table = self.next_table;
        self.next_table += 1 << self.granule;
        assert!(self.next_table <= TABLES_END, "the tables are full");
        table
    }

    /// Map the page of `va` and give the address of its descriptor.
    fn map(&mut self, root: u64, va: u64, leaf: u64) -> u64 {
        self.map_at(root, va, self.granule, leaf | 3)
    }

    /// Put `descriptor` at the level whose entries map `1 << shift` bytes.
    fn map_at(&mut self, root: u64, va: u64, shift: u32, descriptor: u64) -> u64 {
        let stride = self.granule - 3;
        let mut table = root;
        let mut at = self.granule + stride * ((38 - self.granule) / stride);
        loop {
            let entry = table + ((va >> at) & ((1 << stride) - 1)) * 8;
            if at == shift {
                self.put(entry, descriptor);
                return entry;
            }
            table = self.word(entry) & 0x0000_ffff_ffff_f000;
            if table == 0 {
                table = self.table();
                self.put(entry, table | 3);
            }
            at -= stride;
        }
    }
}

/// Call the code at `RUN` and at `KEPT` twice and stop. Then store `x3` at
/// `[x0]`, run `TLBI op, x4` with its barriers, and call both again.
fn program(op: u16) -> [u32; 12] {
    [
        asm::blr(2),
        asm::blr(2),
        asm::blr(5),
        asm::blr(5),
        HVC,
        STR_X3_X0,
        asm::sys(op, 4),
        DSB_ISH,
        asm::ISB,
        asm::blr(2),
        asm::blr(5),
        HVC,
    ]
}

/// Run `program(op)` in the interpreter and in compiled code. `setup` maps
/// the code at the address that it gives, and gives the store: the address
/// and the descriptor. `x1` is what the calls add up to.
fn check(
    name: &str,
    granule: u32,
    (op, argument): (u16, u64),
    setup: impl Fn(&mut Machine) -> (u64, u64, u64),
    x1: u64,
) -> Seen {
    let mut results = Vec::new();
    let mut seen = Seen::default();
    for jit in [false, true] {
        let mut machine = Machine::new(granule, &program(op), jit);
        let (run, entry, descriptor) = setup(&mut machine);
        let state = &mut machine.cpu.state;
        for (register, value) in [
            (0, entry),
            (2, run + AT),
            (3, descriptor),
            (4, argument),
            (5, KEPT + KEPT_AT),
        ] {
            state.set_x(register, value);
        }
        machine.stop();
        let before = machine.cpu.jit_counts();
        machine.cpu.state.set_pc(CODE + 5 * 4);
        assert!(
            matches!(machine.cpu.run(200), Stop::Hypercall { .. }),
            "{name}, jit {jit}: {:?}",
            machine.cpu.state
        );
        assert_eq!(machine.cpu.state.x(1), x1, "{name}, jit {jit}");
        if jit {
            seen = Seen {
                before,
                after: machine.cpu.jit_counts(),
            };
        }
        results.push(machine.cpu.state.slots);
    }
    assert_eq!(results[0], results[1], "{name}");
    seen
}

/// The counts at the stop before the store, and at the end.
#[derive(Default)]
struct Seen {
    before: JitCounts,
    after: JitCounts,
}

impl Seen {
    /// The entries were hit before the `TLBI`, which dropped some of them and
    /// did not empty the cache.
    fn dropped_a_part(&self, name: &str) {
        let (before, after) = (&self.before, &self.after);
        assert!(before.jump_hits >= 1, "{name}: {before:?}");
        let gone = |counts: &JitCounts| counts.jump_drops.dropped + counts.jump_drops.spaces;
        assert_eq!(gone(before), 0, "{name}: {before:?}");
        assert!(gone(after) >= 1, "{name}: {after:?}");
        assert_eq!(after.clears, before.clears, "{name}: {after:?}");
    }
}

const ASID_1: u64 = 1 << 48;

/// The argument of a `TLBI` by range of `2 * (num + 1)` pages from `va`.
fn range(granule: u32, num: u64, va: u64) -> u64 {
    let tg = u64::from(granule - 10) / 2;
    ASID_1 | tg << 46 | num << 39 | (va >> granule & ((1 << 37) - 1))
}

#[test]
fn a_page_mapped_to_other_code_is_not_reached_through_the_jump_cache() {
    for granule in [12, 14, 16] {
        let page = ASID_1 | RUN >> 12;
        let before = RUN - (2 << granule);
        for (name, op, argument) in [
            ("VAE1", VAE1, page),
            ("VALE1", VALE1, page),
            ("VAAE1", VAAE1, page),
            ("VAE1IS", VAE1IS, page),
            ("VAAE1IS", VAAE1IS, page),
            // The last 4K of the page: the operation names the whole of it.
            ("the last 4K", VAAE1, page + (1 << (granule - 12)) - 1),
            ("RVAE1", RVAE1, range(granule, 0, RUN)),
            ("RVAAE1", RVAAE1, range(granule, 1, before)),
            ("RVAAE1IS", RVAAE1IS, range(granule, 1, before)),
            // More than 512 pages of 4K (card #3048).
            ("a long range", RVAAE1, range(granule, 0, RUN) | 2 << 44),
            ("ASIDE1", ASIDE1, ASID_1),
            ("ASIDE1IS", ASIDE1IS, ASID_1),
        ] {
            let name = format!("{name}, granule {granule}");
            let seen = check(
                &name,
                granule,
                (op, argument),
                |machine| {
                    let entry = machine.map(ROOT, RUN, OLD | LEAF | NOT_GLOBAL);
                    (RUN, entry, NEW | LEAF | NOT_GLOBAL | 3)
                },
                1 + 1 + 5,
            );
            seen.dropped_a_part(&name);
        }
    }
}

#[test]
fn a_tlbi_of_a_page_without_code_looks_at_no_entry() {
    let seen = check(
        "a page of data",
        12,
        (VAAE1, 0x40_0300_0000 >> 12),
        |machine| {
            let entry = machine.map(ROOT, RUN, OLD | LEAF);
            // The same descriptor again.
            (RUN, entry, OLD | LEAF | 3)
        },
        3,
    );
    let drops = seen.after.jump_drops;
    assert_eq!((drops.asked, drops.looks, drops.dropped), (1, 0, 0));
    assert_eq!(seen.after.clears, seen.before.clears);
}

#[test]
fn a_block_split_into_pages_is_dropped_whole() {
    // RUN is a block of 2 MiB (4K) or 32 MiB (16K), and the code sits 1 MiB
    // into it. The store puts a table of pages there, which maps the page of
    // the code to other code. The TLBI names another page of the block.
    for (granule, shift, start) in [(12, 21, RUN), (14, 25, 0x40_0200_0000u64)] {
        let output = if shift == 21 { BASE } else { 0x4000_0000 };
        let run = start + (OLD - BASE);
        for (name, op, argument) in [
            ("VAE1", VAE1, ASID_1 | (start + 0x5000) >> 12),
            ("VAAE1IS", VAAE1IS, (start + 0x1f_f000) >> 12),
            ("RVAAE1", RVAAE1, range(granule, 0, start + 0x8_0000)),
        ] {
            let name = format!("{name}, granule {granule}");
            let seen = check(
                &name,
                granule,
                (op, argument),
                |machine| {
                    let entry = machine.map_at(ROOT, start, shift, output | LEAF | 1);
                    let table = machine.table();
                    let index = (run >> granule) & ((1 << (granule - 3)) - 1);
                    machine.put(table + index * 8, NEW | LEAF | 3);
                    (run, entry, table | 3)
                },
                1 + 1 + 5,
            );
            seen.dropped_a_part(&name);
        }
    }
}

#[test]
fn a_page_that_loses_the_right_to_execute_is_not_executed() {
    let seen = check(
        "PXN",
        12,
        (VAE1, ASID_1 | RUN >> 12),
        |machine| {
            let entry = machine.map(ROOT, RUN, OLD | LEAF);
            (RUN, entry, OLD | LEAF | PXN | 3)
        },
        // The third call takes the instruction abort.
        1 + 1,
    );
    seen.dropped_a_part("PXN");
}

#[test]
fn an_asid_used_again_does_not_reach_the_code_of_the_space_before() {
    // ASID 1 with the tables at ROOT, then ASID 2, `TLBI ASIDE1` of ASID 1,
    // and ASID 1 again with other tables. Or the other tables at once, under
    // ASID 1 (card #3048). No new base empties the jump cache: the `TLBI`
    // drops the entries of the ASID, whatever the tables were.
    let program = [
        asm::blr(2),
        asm::blr(2),
        HVC,
        asm::msr(asm::reg::TTBR0_EL1, 7),
        asm::ISB,
        asm::sys(ASIDE1, 4),
        DSB_ISH,
        asm::msr(asm::reg::TTBR0_EL1, 8),
        asm::ISB,
        asm::blr(2),
        HVC,
    ];
    let mut results = Vec::new();
    for (at_once, jit) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut machine = Machine::new(14, &program, jit);
        machine.map(ROOT, RUN, OLD | LEAF | NOT_GLOBAL);
        let other = machine.table();
        machine.map(other, CODE, CODE | LEAF);
        machine.map(other, VECTORS, VECTORS | LEAF);
        machine.map(other, RUN, NEW | LEAF | NOT_GLOBAL);
        let state = &mut machine.cpu.state;
        state.set_x(2, RUN + AT);
        state.set_x(4, ASID_1);
        state.set_x(
            7,
            if at_once {
                other | ASID_1
            } else {
                ROOT | 2 << 48
            },
        );
        state.set_x(8, other | ASID_1);
        machine.stop();
        let before = machine.cpu.jit_counts();
        machine.cpu.state.set_pc(CODE + 3 * 4);
        machine.stop();
        assert_eq!(machine.cpu.state.x(1), 1 + 1 + 5, "jit {jit}");
        if jit {
            let after = machine.cpu.jit_counts();
            let changes = if at_once { 1 } else { 2 };
            assert_eq!(after.jump_spaces - before.jump_spaces, changes, "{after:?}");
            Seen { before, after }.dropped_a_part("an ASID used again");
        }
        results.push(machine.cpu.state.slots);
    }
    assert_eq!(results[0], results[1]);
    assert_eq!(results[2], results[3]);
}

#[test]
fn a_chained_jump_into_a_page_goes_to_its_new_code() {
    // The call reaches a page whose code jumps into the next one with a `B`,
    // and the code there jumps on inside its page. The loop runs in compiled
    // code from turn to turn, before the TLBI of the second page and after.
    const SUBS_X10: u32 = 0xf100_054a;
    const BNE_BACK_2: u32 = 0x54ff_ffc1;
    let program = [
        asm::movz(10, 50, 0),
        asm::blr(2),
        SUBS_X10,
        BNE_BACK_2,
        HVC,
        STR_X3_X0,
        asm::sys(VAAE1, 4),
        DSB_ISH,
        asm::ISB,
        asm::movz(10, 50, 0),
        asm::blr(2),
        SUBS_X10,
        BNE_BACK_2,
        HVC,
    ];
    let mut results = Vec::new();
    for (jit, superblocks) in [(false, false), (true, false), (true, true)] {
        let mut machine = Machine::new(12, &program, jit);
        machine.cpu.set_superblocks(superblocks);
        machine.map(ROOT, RUN, (KEEP + 0x1000) | LEAF);
        let entry = machine.map(ROOT, RUN + 0x1000, (OLD + 0x1000) | LEAF);
        let memory = &mut machine.cpu.memory;
        memory
            .write(KEEP + 0x1000, &asm::bytes(&[asm::b(0x400)]))
            .unwrap();
        for (at, add) in [(OLD, ADD_1), (NEW, ADD_5)] {
            memory
                .write(
                    at + 0x1000,
                    &asm::bytes(&[asm::b(2), HVC, add, asm::b(2), HVC, asm::RET]),
                )
                .unwrap();
        }
        let state = &mut machine.cpu.state;
        state.set_x(0, entry);
        state.set_x(2, RUN);
        state.set_x(3, (NEW + 0x1000) | LEAF | 3);
        state.set_x(4, (RUN + 0x1000) >> 12);
        machine.stop();
        let before = machine.cpu.jit_counts();
        machine.cpu.state.set_pc(CODE + 5 * 4);
        machine.stop();
        assert_eq!(machine.cpu.state.x(1), 50 + 250, "jit {jit}");
        if jit {
            let after = machine.cpu.jit_counts();
            assert!(after.chained > 0 && after.jump_hits > 200, "{after:?}");
            Seen { before, after }.dropped_a_part("the chained jump");
        }
        results.push(machine.cpu.state.slots);
    }
    assert_eq!(results[0], results[1]);
    assert_eq!(results[0], results[2]);
}

/// Two CPUs of a machine, the second with `TLBI op, x4` and a call as its
/// program.
fn with_another(program: &[u32], op: u16, argument: u64, jit: bool) -> (Machine, Machine) {
    let shootdown = Arc::new(Shootdown::new(2));
    let mut first = Machine::new(12, program, jit);
    first.cpu.shootdown = Some((shootdown.clone(), 0));
    let mut second = Machine::new(12, &[asm::sys(op, 4), DSB_ISH, HVC], jit);
    second.cpu.shootdown = Some((shootdown, 1));
    second.cpu.state.set_x(4, argument);
    (first, second)
}

const OF_ANOTHER_CPU: [(u16, u64); 4] = [
    (VAE1IS, ASID_1 | RUN >> 12),
    (VAAE1IS, RUN >> 12),
    (RVAAE1IS, 1 << 46 | RUN >> 12),
    (ASIDE1IS, ASID_1),
];

#[test]
fn a_tlbi_of_another_cpu_drops_the_entries_of_this_one() {
    for (op, argument) in OF_ANOTHER_CPU {
        let mut results = Vec::new();
        // The first CPU stores the descriptor itself, before the TLBI.
        let program = [asm::blr(2), asm::blr(2), STR_X3_X0, HVC, asm::blr(2), HVC];
        for jit in [false, true] {
            let (mut first, mut second) = with_another(&program, op, argument, jit);
            let entry = first.map(ROOT, RUN, OLD | LEAF | NOT_GLOBAL);
            first.cpu.state.set_x(0, entry);
            first.cpu.state.set_x(2, RUN + AT);
            first.cpu.state.set_x(3, NEW | LEAF | NOT_GLOBAL | 3);
            first.stop();
            let before = first.cpu.jit_counts();
            second.stop();
            first.cpu.state.set_pc(CODE + 4 * 4);
            first.stop();
            assert_eq!(first.cpu.state.x(1), 1 + 1 + 5, "{op:#x}, jit {jit}");
            let after = first.cpu.jit_counts();
            assert_eq!(
                after.machine.tlbi.mailed, 1,
                "{op:#x}, jit {jit}: {after:?}"
            );
            if jit {
                Seen { before, after }.dropped_a_part("another CPU");
            }
            results.push(first.cpu.state.slots);
        }
        assert_eq!(results[0], results[1], "{op:#x}");
    }
}

#[test]
fn a_tlbi_of_another_cpu_ends_a_loop_that_runs_in_compiled_code() {
    // The first CPU changes the mapping and then calls through it until the
    // code of the new one sets x9. Its own TLB keeps the old mapping until
    // the TLBI of the other CPU, which runs on its own thread.
    const MOVZ_X9: u32 = 0xd280_0029;
    for (op, argument) in OF_ANOTHER_CPU {
        let program = [
            asm::blr(2),
            STR_X3_X0,
            asm::blr(2),
            // cbz x9, -4
            0xb4ff_ffe9,
            HVC,
        ];
        for jit in [false, true] {
            let (mut first, mut second) = with_another(&program, op, argument, jit);
            let entry = first.map(ROOT, RUN, OLD | LEAF | NOT_GLOBAL);
            first
                .cpu
                .memory
                .write(NEW + AT, &asm::bytes(&[MOVZ_X9, asm::RET]))
                .unwrap();
            first.cpu.state.set_x(0, entry);
            first.cpu.state.set_x(2, RUN + AT);
            first.cpu.state.set_x(3, NEW | LEAF | NOT_GLOBAL | 3);
            assert_eq!(first.cpu.run(1000), Stop::Budget);
            let before = first.cpu.jit_counts();
            std::thread::scope(|scope| {
                let running = scope.spawn(|| first.cpu.run(2_000_000_000));
                std::thread::sleep(std::time::Duration::from_millis(5));
                assert!(matches!(second.cpu.run(100), Stop::Hypercall { .. }));
                let stop = running.join().unwrap();
                assert!(
                    matches!(stop, Stop::Hypercall { .. }),
                    "{op:#x}, jit {jit}: {stop:?}"
                );
            });
            let after = first.cpu.jit_counts();
            assert_eq!(
                after.machine.tlbi.mailed, 1,
                "{op:#x}, jit {jit}: {after:?}"
            );
            if jit {
                Seen { before, after }.dropped_a_part("another CPU");
            }
        }
    }
}
