//! The fast TLB of compiled code (3e DESIGN.md H7, card J3) on programs with
//! the JIT on: what fills it (H7a, H11a), what empties it (H7b), the watch
//! word of a store through it (card S3), and stores into translated code
//! with the JIT on (K6).

use vmlab_hv_tcg::{FlatMemory, Memory};
use vmlab_hv_tcg_aarch64::oracle::asm::{self, op};
use vmlab_hv_tcg_aarch64::sysreg;
use vmlab_hv_tcg_aarch64::{Cpu, State, Stop};

const RAM: u64 = 0x4000_0000;
const CODE: u64 = RAM;
const VECTORS: u64 = RAM + 0x1000;
const ROOT: u64 = RAM + 0x2000;
const TABLE_PAGES: u64 = 16;
const DATA: u64 = RAM + 0x2_0000;
const OTHER: u64 = RAM + 0x2_1000;
/// Where the tests map their data, in the lower half.
const VA: u64 = 0x80_0012_3000;

const VALID_PAGE: u64 = 3;
const AF: u64 = 1 << 10;
const USER: u64 = 1 << 6;
const READ_ONLY: u64 = 1 << 7;
const NOT_GLOBAL: u64 = 1 << 11;
const NO_EXECUTE: u64 = 3 << 53;

const HVC: u32 = 0xd400_0002;

/// The levels of the tables of the fast TLB.
const EL0: usize = 0;
const EL1: usize = 1;

struct Machine {
    cpu: Cpu<FlatMemory>,
    next_table: u64,
}

impl Machine {
    /// A CPU at EL1 with the MMU on and the JIT on, 48 bits in each half,
    /// the 4K granule, and `words` at `CODE`, mapped at its own address.
    /// Every exception ends a run at the call that fills the vector table.
    fn new(words: &[u32]) -> Self {
        Self::with_state(State::reset(CODE), words)
    }

    /// The same from `state`, which starts at `CODE`.
    fn with_state(mut state: State, words: &[u32]) -> Self {
        let mut data = vec![0u8; 0x10_0000];
        data[..words.len() * 4].copy_from_slice(&asm::bytes(words));
        for word in data[0x1000..0x2000].as_chunks_mut::<4>().0 {
            *word = HVC.to_le_bytes();
        }
        let regs = &mut state.system.regs;
        regs[sysreg::reg::VBAR_EL1] = VECTORS;
        regs[sysreg::reg::TTBR0_EL1] = ROOT | 1 << 48;
        regs[sysreg::reg::TTBR1_EL1] = ROOT;
        regs[sysreg::reg::TCR_EL1] = 16 | 16 << 16 | 2 << 30 | 2 << 32 | 1 << 36;
        regs[sysreg::reg::MAIR_EL1] = 0x04ff;
        regs[sysreg::reg::SCTLR_EL1] |= sysreg::sctlr::M;
        state.refresh();
        let mut cpu = Cpu::new(FlatMemory::new(RAM, data), state);
        cpu.set_jit(true).expect("the JIT starts");
        cpu.set_jit_counting(true);
        let mut machine = Self {
            cpu,
            next_table: ROOT + 0x1000,
        };
        machine.map(CODE, CODE | AF | USER | READ_ONLY);
        machine.map(VECTORS, VECTORS | AF | READ_ONLY);
        machine
    }

    fn word(&mut self, address: u64) -> u64 {
        let mut bytes = [0u8; 8];
        self.cpu.memory.read(address, &mut bytes).unwrap();
        u64::from_le_bytes(bytes)
    }

    /// Map the 4K page of `va` with the page descriptor `leaf`.
    fn map(&mut self, va: u64, leaf: u64) -> u64 {
        self.map_in(ROOT, va, leaf)
    }

    /// A table of level 0 for another address space, which shares the
    /// first 512 GiB of the tables at `ROOT` (the code and the vectors).
    fn root(&mut self) -> u64 {
        let root = self.next_table;
        self.next_table += 0x1000;
        let first = self.word(ROOT);
        self.cpu.memory.write(root, &first.to_le_bytes()).unwrap();
        root
    }

    /// Map the 4K page of `va` in the tables at `root`.
    fn map_in(&mut self, root: u64, va: u64, leaf: u64) -> u64 {
        let mut table = root;
        for level in 0..3 {
            let entry = table + ((va >> (39 - 9 * level)) & 0x1ff) * 8;
            let mut next = self.word(entry) & 0x0000_ffff_ffff_f000;
            if next == 0 {
                next = self.next_table;
                self.next_table += 0x1000;
                assert!(next < ROOT + TABLE_PAGES * 0x1000, "the tables are full");
                self.cpu
                    .memory
                    .write(entry, &(next | 3).to_le_bytes())
                    .unwrap();
            }
            table = next;
        }
        let entry = table + ((va >> 12) & 0x1ff) * 8;
        self.cpu
            .memory
            .write(entry, &(leaf | VALID_PAGE).to_le_bytes())
            .unwrap();
        entry
    }

    /// Run from the start of the code to the call at its end.
    fn run(&mut self) {
        self.cpu.state.set_pc(CODE);
        assert!(matches!(self.cpu.run(100), Stop::Hypercall { .. }));
    }

    /// Whether the fast TLB holds the page of `va` for `level`.
    fn holds(&self, level: usize, write: bool, va: u64) -> bool {
        self.cpu
            .fast_tlb()
            .expect("the JIT is on")
            .lookup(level, write, va & !0xfff, 8)
            .is_some()
    }

    fn misses(&self) -> u64 {
        self.cpu.jit_counts().tlb_misses
    }
}

fn ldr(rt: u32, rn: u32) -> u32 {
    0xf940_0000 | rn << 5 | rt
}

fn str(rt: u32, rn: u32) -> u32 {
    0xf900_0000 | rn << 5 | rt
}

fn ldtr(rt: u32, rn: u32) -> u32 {
    0xf840_0800 | rn << 5 | rt
}

fn sttr(rt: u32, rn: u32) -> u32 {
    0xf800_0800 | rn << 5 | rt
}

fn ldxr(rt: u32, rn: u32) -> u32 {
    0xc85f_7c00 | rn << 5 | rt
}

fn stxr(rs: u32, rt: u32, rn: u32) -> u32 {
    0xc800_7c00 | rs << 16 | rn << 5 | rt
}

#[test]
fn a_load_and_a_store_of_ram_fill_the_tables_of_their_level_and_then_hit() {
    let mut machine = Machine::new(&[ldr(1, 0), str(1, 2), HVC]);
    machine.map(VA, DATA | AF | NO_EXECUTE);
    machine.map(VA + 0x1000, OTHER | AF | NO_EXECUTE);
    machine
        .cpu
        .memory
        .write(DATA + 0x10, &0x1122_3344u64.to_le_bytes())
        .unwrap();
    machine.cpu.state.set_x(0, VA + 0x10);
    machine.cpu.state.set_x(2, VA + 0x1ff8);
    machine.run();
    assert_eq!(machine.cpu.taken, None);
    assert_eq!(machine.cpu.state.x(1), 0x1122_3344);
    assert_eq!(machine.word(OTHER + 0xff8), 0x1122_3344);
    // A read entry for the load, a write entry for the store, at EL1.
    assert!(machine.holds(EL1, false, VA));
    assert!(machine.holds(EL1, true, VA + 0x1000));
    assert!(!machine.holds(EL1, true, VA) && !machine.holds(EL1, false, VA + 0x1000));
    assert!(!machine.holds(EL0, false, VA) && !machine.holds(EL0, true, VA + 0x1000));
    assert_eq!(machine.misses(), 2);
    // Again: both hit, and both reach the memory.
    machine
        .cpu
        .memory
        .write(DATA + 0x10, &0x5566u64.to_le_bytes())
        .unwrap();
    machine.run();
    assert_eq!(machine.misses(), 2);
    assert_eq!(machine.cpu.jit_counts().tlb_accesses, 4);
    assert_eq!(machine.word(OTHER + 0xff8), 0x5566);
}

#[test]
fn an_access_that_is_not_aligned_hits_in_its_page_and_misses_across_it() {
    // N10 (card T3-D1): a load at an address that is not a multiple of 8
    // hits once its page is in the table, and a store that crosses into the
    // next page misses every time, though both pages are mapped.
    let mut machine = Machine::new(&[ldr(1, 0), str(1, 2), HVC]);
    machine.map(VA, DATA | AF | NO_EXECUTE);
    machine.map(VA + 0x1000, OTHER | AF | NO_EXECUTE);
    let value = 0x1122_3344_5566_7788u64;
    machine
        .cpu
        .memory
        .write(DATA + 0x13, &value.to_le_bytes())
        .unwrap();
    machine.cpu.state.set_x(0, VA + 0x13);
    machine.cpu.state.set_x(2, VA + 0xffc);
    machine.run();
    assert_eq!(machine.cpu.taken, None);
    assert_eq!(machine.cpu.state.x(1), value);
    assert_eq!(machine.misses(), 2);
    assert!(machine.holds(EL1, false, VA));
    machine.run();
    assert_eq!(machine.cpu.taken, None);
    assert_eq!(machine.misses(), 3);
    assert_eq!(machine.cpu.jit_counts().tlb_accesses, 4);
    // The store wrote its 8 bytes, 4 in each page.
    assert_eq!(machine.word(DATA + 0xff8) >> 32, value & 0xffff_ffff);
    assert_eq!(machine.word(OTHER) & 0xffff_ffff, value >> 32);
}

#[test]
fn a_device_page_fills_nothing_while_blocks_check_no_alignment() {
    // The MMU on and SCTLR_EL1.A clear: Device memory (MAIR index 1) asks
    // for the alignment of the access, and the inlined lookup does not
    // check it, so the page gets no entry and every access is a miss that
    // the Rust path checks.
    let mut machine = Machine::new(&[ldr(1, 0), HVC]);
    machine.map(VA, DATA | AF | NO_EXECUTE | 1 << 2);
    machine
        .cpu
        .memory
        .write(DATA + 0x10, &0x99u64.to_le_bytes())
        .unwrap();
    machine.cpu.state.set_x(0, VA + 0x10);
    for misses in 1..=2 {
        machine.run();
        assert_eq!(machine.cpu.taken, None);
        assert_eq!(machine.cpu.state.x(1), 0x99);
        assert_eq!(machine.misses(), misses);
    }
    assert!(machine.cpu.fast_tlb().expect("the JIT is on").is_empty());
    // The same load at an address that is not a multiple of 8 takes the
    // alignment fault.
    machine.cpu.state.set_x(0, VA + 0x13);
    machine.cpu.state.set_pc(CODE);
    assert!(matches!(machine.cpu.run(100), Stop::Hypercall { .. }));
    assert!(machine.cpu.taken.is_some());
}

#[test]
fn an_access_of_el0_fills_the_tables_of_el0() {
    let mut machine = Machine::new(&[ldr(1, 0), str(1, 2), HVC]);
    machine.map(VA, DATA | AF | USER | NO_EXECUTE);
    machine.cpu.state.set_x(0, VA + 0x10);
    machine.cpu.state.set_x(2, VA + 0x20);
    assert!(machine.cpu.state.set_cpsr(0x3c0));
    // The call at the end is undefined at EL0: the run ends in its vector.
    assert!(matches!(machine.cpu.run(100), Stop::Hypercall { .. }));
    assert!(machine.holds(EL0, false, VA) && machine.holds(EL0, true, VA));
    assert!(!machine.holds(EL1, false, VA) && !machine.holds(EL1, true, VA));
}

#[test]
fn an_unprivileged_access_of_el1_fills_the_tables_of_el0_and_then_hits() {
    // Card #1221: `LDTR` and `STTR` at EL1 are made as EL0, so they fill
    // the tables of EL0 and hit there, inline, from then on.
    let mut machine = Machine::new(&[ldtr(1, 0), sttr(1, 2), HVC]);
    machine.map(VA, DATA | AF | USER | NO_EXECUTE);
    machine
        .cpu
        .memory
        .write(DATA + 0x10, &0x7788u64.to_le_bytes())
        .unwrap();
    machine.cpu.state.set_x(0, VA + 0x10);
    machine.cpu.state.set_x(2, VA + 0x20);
    machine.run();
    assert_eq!(machine.cpu.taken, None);
    assert_eq!(machine.word(DATA + 0x20), 0x7788);
    assert!(machine.holds(EL0, false, VA) && machine.holds(EL0, true, VA));
    assert!(!machine.holds(EL1, false, VA) && !machine.holds(EL1, true, VA));
    assert_eq!(machine.misses(), 2);
    // Again: both hit, and both reach the memory.
    machine
        .cpu
        .memory
        .write(DATA + 0x10, &0x99aau64.to_le_bytes())
        .unwrap();
    machine.run();
    assert_eq!(machine.cpu.taken, None);
    assert_eq!(machine.misses(), 2);
    assert_eq!(machine.cpu.jit_counts().tlb_accesses, 4);
    assert_eq!(machine.word(DATA + 0x20), 0x99aa);
}

#[test]
fn an_unprivileged_access_does_not_hit_the_entries_of_el1() {
    // A page of EL1 alone: the load of EL1 fills the read table of EL1, and
    // the `LDTR` after it misses in the tables of EL0 and takes the
    // permission fault of EL0, filling nothing there.
    let mut machine = Machine::new(&[ldr(1, 0), ldtr(3, 0), HVC]);
    machine.map(VA, DATA | AF | NO_EXECUTE);
    machine.cpu.state.set_x(0, VA + 0x10);
    machine.cpu.state.set_x(3, 0x55);
    for _ in 0..2 {
        machine.cpu.taken = None;
        machine.cpu.state.set_pc(CODE);
        assert!(matches!(machine.cpu.run(100), Stop::Hypercall { .. }));
        let taken = machine.cpu.taken.expect("the LDTR faults");
        assert_eq!(taken.from, CODE + 4);
        assert_eq!(machine.cpu.state.x(3), 0x55);
        assert!(machine.holds(EL1, false, VA));
        assert!(!machine.holds(EL0, false, VA) && !machine.holds(EL0, true, VA));
    }
    // A page that EL0 may read and not write: `STTR` faults after an
    // `LDTR` filled the read table of EL0, and fills no write entry.
    let mut machine = Machine::new(&[ldtr(1, 0), sttr(1, 0), HVC]);
    machine.map(VA, DATA | AF | USER | READ_ONLY | NO_EXECUTE);
    machine.cpu.state.set_x(0, VA + 0x10);
    assert!(matches!(machine.cpu.run(100), Stop::Hypercall { .. }));
    let taken = machine.cpu.taken.expect("the STTR faults");
    assert_eq!(taken.from, CODE + 4);
    assert!(machine.holds(EL0, false, VA));
    assert!(!machine.holds(EL0, true, VA) && !machine.holds(EL1, true, VA));
}

#[test]
fn a_page_without_the_write_permission_takes_only_a_read_entry() {
    let mut machine = Machine::new(&[ldr(1, 0), str(1, 0), HVC]);
    machine.map(VA, DATA | AF | READ_ONLY | NO_EXECUTE);
    machine.cpu.state.set_x(0, VA + 0x10);
    assert!(matches!(machine.cpu.run(100), Stop::Hypercall { .. }));
    // The store took its permission fault.
    assert!(machine.cpu.taken.is_some());
    assert!(machine.holds(EL1, false, VA));
    assert!(!machine.holds(EL1, true, VA));
}

#[test]
fn a_memory_without_host_pages_fills_nothing() {
    /// `FlatMemory` without its host pages: every access is a call, as for
    /// a device.
    struct Calls(FlatMemory);
    impl Memory for Calls {
        fn read(&mut self, address: u64, bytes: &mut [u8]) -> vmlab_hv_tcg::Result<()> {
            self.0.read(address, bytes)
        }
        fn write(&mut self, address: u64, bytes: &[u8]) -> vmlab_hv_tcg::Result<()> {
            self.0.write(address, bytes)
        }
        fn generation(&self) -> u64 {
            self.0.generation()
        }
        fn load_reserved(&mut self, address: u64, bytes: &mut [u8]) -> vmlab_hv_tcg::Result<u64> {
            self.0.load_reserved(address, bytes)
        }
        fn store_conditional(
            &mut self,
            address: u64,
            bytes: &[u8],
            generation: u64,
        ) -> vmlab_hv_tcg::Result<bool> {
            self.0.store_conditional(address, bytes, generation)
        }
        fn transaction_lock(&self) -> Option<std::sync::Arc<parking_lot::ReentrantMutex<()>>> {
            None
        }
    }
    let mut data = vec![0u8; 0x4000];
    data[..12].copy_from_slice(&asm::bytes(&[ldr(1, 0), str(1, 2), HVC]));
    let mut cpu = Cpu::new(Calls(FlatMemory::new(RAM, data)), State::reset(RAM));
    cpu.set_jit(true).expect("the JIT starts");
    cpu.set_jit_counting(true);
    cpu.state.set_x(0, RAM + 0x2000);
    cpu.state.set_x(2, RAM + 0x3000);
    assert!(matches!(cpu.run(100), Stop::Hypercall { .. }));
    assert_eq!(cpu.taken, None);
    assert!(cpu.fast_tlb().expect("the JIT is on").is_empty());
    assert_eq!(cpu.jit_counts().tlb_misses, 2);
}

#[test]
fn a_page_that_gets_translated_code_loses_its_write_entries() {
    // H11a: str x1, [x0] ; blr x3 into the page of the store, whose first
    // word is the call that ends the run.
    let mut machine = Machine::new(&[str(1, 0), asm::blr(3), HVC]);
    machine.map(VA, DATA | AF);
    machine
        .cpu
        .memory
        .write(DATA, &u64::from(HVC).to_le_bytes())
        .unwrap();
    machine.cpu.state.set_x(0, VA + 0x100);
    machine.cpu.state.set_x(3, VA + 0x800);
    // First only the store: the page has a write entry.
    machine.cpu.state.set_pc(CODE);
    machine.cpu.step().unwrap();
    assert!(machine.holds(EL1, true, VA));
    machine
        .cpu
        .memory
        .write(DATA + 0x800, &u64::from(HVC).to_le_bytes())
        .unwrap();
    machine.cpu.state.set_pc(CODE);
    assert!(matches!(machine.cpu.run(100), Stop::Hypercall { pc, .. } if pc == VA + 0x800));
    assert!(!machine.holds(EL1, true, VA));
}

#[test]
fn a_store_under_an_exclusive_mark_hits_the_write_table_and_keeps_the_mark() {
    // ldxr x2, [x0] ; str x1, [x4] ; stxr w5, x3, [x0]
    let mut machine = Machine::new(&[ldxr(2, 0), str(1, 4), stxr(5, 3, 0), HVC]);
    machine.map(VA, DATA | AF | NO_EXECUTE);
    machine.map(VA + 0x1000, OTHER | AF | NO_EXECUTE);
    machine.cpu.state.set_x(0, VA);
    machine.cpu.state.set_x(1, 0x1234);
    machine.cpu.state.set_x(3, 0x5678);
    machine.cpu.state.set_x(4, VA + 0x1008);
    machine.run();
    assert_eq!(machine.cpu.taken, None);
    // The store under the mark filled the write entry of its page.
    assert!(machine.holds(EL1, true, VA + 0x1000));
    assert_eq!(machine.cpu.state.x(5), 0, "the exclusive store wrote");
    // The next run makes the store inline (card #2916).
    let misses = machine.misses();
    machine.run();
    assert_eq!(machine.misses(), misses);
    assert_eq!(machine.cpu.state.x(5), 0, "the exclusive store wrote");
    assert_eq!(machine.word(DATA), 0x5678);
    assert_eq!(machine.word(OTHER + 8), 0x1234);
}

#[test]
fn an_inlined_store_to_the_marked_word_fails_the_exclusive_store_when_it_changes_the_value() {
    // The program of the test above with the plain store at the marked
    // address, as `Side::store` does it: the mark stays and the value is
    // compared.
    let mut machine = Machine::new(&[ldxr(2, 0), str(1, 4), stxr(5, 3, 0), HVC]);
    machine.map(VA, DATA | AF | NO_EXECUTE);
    for (stored, failed) in [(0x1234, 1), (0x5678, 0)] {
        // The second round of each value finds the write entry.
        for _ in 0..2 {
            machine
                .cpu
                .memory
                .write(DATA, &0x5678u64.to_le_bytes())
                .unwrap();
            machine.cpu.state.set_x(0, VA);
            machine.cpu.state.set_x(1, stored);
            machine.cpu.state.set_x(3, 0x9abc);
            machine.cpu.state.set_x(4, VA);
            machine.run();
            assert_eq!(machine.cpu.state.x(5), failed);
            let left = if failed == 1 { stored } else { 0x9abc };
            assert_eq!(machine.word(DATA), left);
        }
    }
    assert!(machine.holds(EL1, true, VA));
}

#[test]
fn the_store_after_an_exclusive_store_takes_the_write_table_again_in_the_same_run() {
    // ldxr x2, [x0] ; stxr w5, x1, [x0] ; str x1, [x4]
    let mut machine = Machine::new(&[ldxr(2, 0), stxr(5, 1, 0), str(1, 4), HVC]);
    machine.map(VA, DATA | AF | NO_EXECUTE);
    machine.map(VA + 0x1000, OTHER | AF | NO_EXECUTE);
    machine.cpu.state.set_x(0, VA);
    machine.cpu.state.set_x(1, 0x1234);
    machine.cpu.state.set_x(4, VA + 0x1008);
    // The write entry of the plain store is there before the run.
    machine.cpu.state.set_pc(CODE + 8);
    machine.cpu.step().unwrap();
    assert!(machine.holds(EL1, true, VA + 0x1000));
    let misses = machine.misses();
    machine.run();
    assert_eq!(machine.cpu.taken, None);
    assert_eq!(machine.cpu.state.x(5), 0, "the exclusive store wrote");
    assert_eq!(machine.word(DATA), 0x1234);
    assert_eq!(machine.word(OTHER + 8), 0x1234);
    // The exclusive store ended the mark, so the plain store after it hit
    // the write table and did not come to the thunk (card #1216).
    assert_eq!(machine.misses(), misses);
}

#[test]
fn after_an_eret_in_the_run_the_store_after_an_exclusive_store_takes_the_table_of_el0() {
    // At EL1: str x3, [x4] ; eret. Then at EL0, in the same run once the
    // blocks are compiled: ldxr x2, [x0] ; stxr w5, x1, [x0] ; str x1, [x4].
    // The page of x4 only EL1 may write, so the store of EL0 faults.
    let mut machine = Machine::new(&[
        str(3, 4),
        asm::ERET,
        ldxr(2, 0),
        stxr(5, 1, 0),
        str(1, 4),
        HVC,
    ]);
    machine.map(VA, DATA | AF | USER | NO_EXECUTE);
    machine.map(VA + 0x1000, OTHER | AF | NO_EXECUTE);
    let pass = |machine: &mut Machine| {
        let state = &mut machine.cpu.state;
        state.set_x(0, VA);
        state.set_x(1, 0xbad);
        state.set_x(3, 0x600d);
        state.set_x(4, VA + 0x1008);
        state.system.regs[sysreg::reg::ELR_EL1] = CODE + 8;
        state.system.regs[sysreg::reg::SPSR_EL1] = 0;
        state.system.regs[sysreg::reg::FAR_EL1] = 0;
        machine.run();
        // The fault of the store of EL0 reached the vector of EL1.
        assert_eq!(
            machine.cpu.state.system.regs[sysreg::reg::FAR_EL1],
            VA + 0x1008
        );
        assert_eq!(machine.word(OTHER + 8), 0x600d, "EL0 wrote a page of EL1");
        assert_eq!(machine.cpu.state.x(5), 0, "the exclusive store wrote");
    };
    // The first pass compiles the blocks of both levels.
    pass(&mut machine);
    assert!(machine.holds(EL1, true, VA + 0x1000));
    // The second goes on past the ERET in the run of EL1 (card T3-D2).
    let served = machine.cpu.jit_counts().terminal_served.iter().sum::<u64>();
    pass(&mut machine);
    assert!(
        machine.cpu.jit_counts().terminal_served.iter().sum::<u64>() > served,
        "the ERET was served in the run"
    );
}

#[test]
fn compiled_code_reads_the_entries_of_its_asid_and_keeps_those_of_the_last() {
    // Card V6: two processes map `VA` to two pages. Each ASID has its own
    // set of tables, which compiled code reads from the access after the
    // `MSR`, and which waits while the other ASID runs.
    let mut machine = Machine::new(&[
        ldr(1, 0),
        asm::msr(asm::reg::TTBR0_EL1, 3),
        asm::ISB,
        ldr(2, 0),
        asm::msr(asm::reg::TTBR0_EL1, 4),
        asm::ISB,
        ldr(5, 0),
        HVC,
    ]);
    machine.map(VA, DATA | AF | NOT_GLOBAL | NO_EXECUTE);
    let other = machine.root();
    machine.map_in(other, VA, OTHER | AF | NOT_GLOBAL | NO_EXECUTE);
    machine
        .cpu
        .memory
        .write(DATA, &0x1111u64.to_le_bytes())
        .unwrap();
    machine
        .cpu
        .memory
        .write(OTHER, &0x2222u64.to_le_bytes())
        .unwrap();
    machine.cpu.state.set_x(0, VA);
    machine.cpu.state.set_x(3, other | 2 << 48);
    machine.cpu.state.set_x(4, ROOT | 1 << 48);
    for misses in [2, 2] {
        machine.cpu.state.set_x(1, 0);
        machine.cpu.state.set_x(2, 0);
        machine.cpu.state.set_x(5, 0);
        machine.run();
        assert_eq!(machine.cpu.taken, None);
        let state = &machine.cpu.state;
        assert_eq!(
            (state.x(1), state.x(2), state.x(5)),
            (0x1111, 0x2222, 0x1111)
        );
        // The load after the switch back hits the set that ASID 1 kept,
        // and the second run misses nowhere.
        assert_eq!(machine.misses(), misses);
    }
    assert!(machine.holds(EL1, false, VA));
}

#[test]
fn every_flush_of_the_tlb_empties_the_fast_tlb() {
    // ldr x1, [x0] ; <the operation of x3> ; then the end.
    let mut cases: Vec<(&str, u32, u64, bool)> = vec![
        ("TLBI VMALLE1", asm::sys(op::TLBI_VMALLE1, 3), 0, true),
        (
            "TLBI VAAE1 of the page",
            asm::sys(op::TLBI_VAAE1, 3),
            VA >> 12,
            true,
        ),
        (
            "TLBI VAAE1 of another page",
            asm::sys(op::TLBI_VAAE1, 3),
            (VA >> 12) + 1,
            false,
        ),
        // The fast TLB holds the entries of the ASID of now only (card V6).
        (
            "TLBI ASIDE1 of another ASID",
            asm::sys(0x043a, 3),
            2 << 48,
            false,
        ),
        (
            "TLBI ASIDE1 of the ASID of now",
            asm::sys(0x043a, 3),
            1 << 48,
            true,
        ),
        (
            "TTBR0_EL1 with another ASID",
            asm::msr(asm::reg::TTBR0_EL1, 3),
            ROOT | 2 << 48,
            true,
        ),
        (
            "TTBR0_EL1 as it was",
            asm::msr(asm::reg::TTBR0_EL1, 3),
            ROOT | 1 << 48,
            false,
        ),
    ];
    let sctlr = State::reset(CODE).system.regs[sysreg::reg::SCTLR_EL1] | sysreg::sctlr::M;
    cases.push((
        "SCTLR_EL1 with A",
        asm::msr(asm::reg::SCTLR_EL1, 3),
        sctlr | sysreg::sctlr::A,
        true,
    ));
    let tcr = 16 | 16 << 16 | 2 << 30 | 2 << 32 | 1 << 36;
    cases.push((
        "TCR_EL1 with 8 bits of ASID",
        asm::msr(asm::reg::TCR_EL1, 3),
        tcr & !(1 << 36),
        true,
    ));
    let mut cases: Vec<_> = cases
        .into_iter()
        .map(|(name, operation, argument, flushed)| (name, operation, argument, flushed, false))
        .collect();
    // A global entry stays across a TLBI of the ASID of now, as in the TLB
    // (card V6), and goes with a TLBI of all. Another ASID reads a set of
    // its own, which holds nothing yet.
    cases.extend([
        (
            "TTBR0_EL1 with another ASID, a global entry",
            asm::msr(asm::reg::TTBR0_EL1, 3),
            ROOT | 2 << 48,
            true,
            true,
        ),
        (
            "TLBI ASIDE1 of the ASID of now, a global entry",
            asm::sys(0x043a, 3),
            1 << 48,
            false,
            true,
        ),
        (
            "TLBI VMALLE1, a global entry",
            asm::sys(op::TLBI_VMALLE1, 3),
            0,
            true,
            true,
        ),
    ]);
    for (name, operation, argument, flushed, global) in cases {
        let mut machine = Machine::new(&[ldr(1, 0), operation, asm::ISB, HVC]);
        let scope = if global { 0 } else { NOT_GLOBAL };
        machine.map(VA, DATA | AF | scope | NO_EXECUTE);
        machine.cpu.state.set_x(0, VA);
        machine.cpu.state.set_x(3, argument);
        machine.cpu.state.set_pc(CODE);
        machine.cpu.step().unwrap();
        assert!(machine.holds(EL1, false, VA), "{name}");
        assert!(
            matches!(machine.cpu.run(10), Stop::Hypercall { .. }),
            "{name}"
        );
        assert_eq!(machine.cpu.taken, None, "{name}");
        assert_eq!(!machine.holds(EL1, false, VA), flushed, "{name}");
    }
    // A new state from outside, and a new memory.
    let mut machine = Machine::new(&[ldr(1, 0), HVC]);
    machine.map(VA, DATA | AF | NO_EXECUTE);
    machine.cpu.state.set_x(0, VA);
    machine.run();
    assert!(machine.holds(EL1, false, VA));
    let state = machine.cpu.state.clone();
    machine.cpu.replace_state(state);
    assert!(machine.cpu.fast_tlb().expect("the JIT stays on").is_empty());
}

#[test]
fn a_store_through_the_fast_tlb_into_a_watched_page_moves_its_stamp() {
    let mut machine = Machine::new(&[str(1, 0), HVC]);
    machine.map(VA, DATA | AF | NO_EXECUTE);
    machine.cpu.state.set_x(0, VA + 0x40);
    machine.cpu.state.set_x(1, 7);
    machine.run();
    assert!(machine.holds(EL1, true, VA));
    // Another CPU translates code of the page: its watch word is odd.
    let word = machine.cpu.memory.watch_code(DATA).expect("a watch word");
    let stamp = machine.cpu.memory.code_stamp(DATA, 4).expect("a stamp");
    let misses = machine.misses();
    machine.cpu.state.set_x(1, 8);
    machine.run();
    // The store hit, wrote, and moved the stamp of the page.
    assert_eq!(machine.misses(), misses);
    assert_eq!(machine.word(DATA + 0x40), 8);
    let now = machine.cpu.memory.code_stamp(DATA, 4).expect("a stamp");
    assert_ne!(now.generation, stamp.generation);
    assert!(!machine.cpu.memory.watch_holds(DATA, word));
}

/// `LDADD Xs, Xt, [Xn]`.
fn ldadd(rs: u32, rt: u32, rn: u32) -> u32 {
    0xf820_0000 | rs << 16 | rn << 5 | rt
}

/// `CASAL Xs, Xt, [Xn]`.
fn casal(rs: u32, rt: u32, rn: u32) -> u32 {
    0xc8e0_fc00 | rs << 16 | rn << 5 | rt
}

fn atomics(words: &[u32]) -> Machine {
    Machine::with_state(State::reset_as(CODE, &sysreg::V8_5), words)
}

/// Card #3217: the first atomic in a page runs in the thunk and fills the
/// write table of its level, and the ones after it are made in compiled code.
#[test]
fn an_atomic_fills_the_write_table_and_the_next_one_is_inline() {
    let mut machine = atomics(&[ldadd(1, 2, 0), casal(3, 4, 0), HVC]);
    machine.map(VA, DATA | AF | NO_EXECUTE);
    machine.cpu.state.set_x(0, VA + 0x40);
    machine.cpu.state.set_x(1, 5);
    machine.cpu.state.set_x(3, 5);
    machine.cpu.state.set_x(4, 9);
    machine.run();
    assert_eq!(machine.cpu.taken, None);
    assert_eq!((machine.cpu.state.x(2), machine.cpu.state.x(3)), (0, 5));
    assert_eq!(machine.word(DATA + 0x40), 9);
    assert!(machine.holds(EL1, true, VA) && !machine.holds(EL1, false, VA));
    // The compare already hit the entry of the add before it.
    let counts = machine.cpu.jit_counts();
    assert_eq!((counts.tlb_accesses, counts.tlb_misses), (2, 1));
    assert_eq!(counts.machine.atomics, 1);
    // The compare finds 14 now, not 5, and writes nothing.
    machine.run();
    assert_eq!((machine.cpu.state.x(2), machine.cpu.state.x(3)), (9, 14));
    assert_eq!(machine.word(DATA + 0x40), 14);
    let counts = machine.cpu.jit_counts();
    assert_eq!((counts.tlb_accesses, counts.tlb_misses), (4, 1));
    assert_eq!(counts.machine.atomics, 1);
}

/// An atomic in a page that EL1 may only read never hits, also after a load
/// filled the read table, and takes the fault of a write.
#[test]
fn an_atomic_in_a_page_without_the_write_permission_faults_each_time() {
    let mut machine = atomics(&[ldr(5, 0), casal(3, 4, 0), HVC]);
    machine.map(VA, DATA | AF | READ_ONLY | NO_EXECUTE);
    machine.cpu.state.set_x(0, VA + 0x40);
    machine.cpu.state.set_x(3, 1);
    for _ in 0..2 {
        machine.cpu.taken = None;
        machine.run();
        assert_eq!(machine.cpu.taken.expect("a fault").from, CODE + 4);
        assert!(machine.holds(EL1, false, VA) && !machine.holds(EL1, true, VA));
        assert_eq!(machine.cpu.state.x(3), 1);
    }
}

#[test]
fn an_inline_atomic_into_a_watched_page_moves_its_stamp_only_where_it_wrote() {
    let mut machine = atomics(&[casal(3, 4, 0), HVC]);
    machine.map(VA, DATA | AF | NO_EXECUTE);
    machine.cpu.state.set_x(0, VA + 0x40);
    machine.cpu.state.set_x(4, 7);
    machine.run();
    assert!(machine.holds(EL1, true, VA));
    // Another CPU translates code of the page: its watch word is odd.
    let word = machine.cpu.memory.watch_code(DATA).expect("a watch word");
    let stamp = machine.cpu.memory.code_stamp(DATA, 4).expect("a stamp");
    let misses = machine.misses();
    // The memory holds 7, not 0: no write.
    machine.cpu.state.set_x(3, 0);
    machine.run();
    assert_eq!(machine.cpu.state.x(3), 7);
    let now = machine.cpu.memory.code_stamp(DATA, 4).expect("a stamp");
    assert_eq!(now.generation, stamp.generation);
    assert!(machine.cpu.memory.watch_holds(DATA, word));
    // It holds 7: the compare writes, and the page ends.
    machine.cpu.state.set_x(4, 8);
    machine.run();
    assert_eq!(machine.misses(), misses);
    assert_eq!(machine.word(DATA + 0x40), 8);
    let now = machine.cpu.memory.code_stamp(DATA, 4).expect("a stamp");
    assert_ne!(now.generation, stamp.generation);
    assert!(!machine.cpu.memory.watch_holds(DATA, word));
}

/// Card #3288: a page that the guarded level may write and the normal level may
/// only read, as the page tables of a kernel with a page table monitor. The
/// entry that the atomic of the monitor filled serves no atomic of the kernel,
/// which faults and writes nothing, also when the two levels take turns.
#[test]
fn an_atomic_of_the_guarded_level_gives_the_normal_level_no_entry() {
    use vmlab_hv_tcg_aarch64::gxf::{config, perm};
    // `HVC` goes to EL2 on this model: the code and the vectors end in a loop.
    const STAY: u32 = 0x1400_0000;
    let state = State::reset_as(CODE, &sysreg::APPLE_M1_ICESTORM);
    let mut machine = Machine::with_state(state, &[ldadd(1, 2, 0), STAY]);
    for at in (VECTORS..VECTORS + 0x1000).step_by(4) {
        let stay = STAY.to_le_bytes();
        machine.cpu.memory.write(at, &stay).unwrap();
    }
    machine.map(VA, DATA | AF | NO_EXECUTE);
    machine.cpu.state.set_x(0, VA + 0x40);
    machine.cpu.state.set_x(1, 1);
    // The rights by the index of a leaf: 5 is read and execute at both levels,
    // for the code (12) and the vectors (8); 14 is read at the normal level, and
    // read and write at the guarded one, for the data (3).
    machine.cpu.state.gxf.sprr_config = config::EN;
    machine.cpu.state.gxf.perm[perm::EL1] = 5 << (4 * 12) | 5 << (4 * 8) | 14 << (4 * 3);
    let run = |machine: &mut Machine, guarded: bool| {
        machine.cpu.state.gxf.guarded = guarded;
        machine.cpu.state.refresh();
        machine.cpu.state.set_pc(CODE);
        assert_eq!(machine.cpu.run(20), Stop::Budget);
        machine.cpu.taken.take().map(|taken| taken.from)
    };
    for round in 1..=3 {
        for _ in 0..2 {
            assert_eq!(run(&mut machine, true), None, "round {round}");
        }
        assert!(machine.holds(EL1, true, VA));
        assert_eq!(machine.word(DATA + 0x40), 2 * round);
        assert_eq!(run(&mut machine, false), Some(CODE), "round {round}");
        assert!(!machine.holds(EL1, true, VA));
        assert_eq!(machine.word(DATA + 0x40), 2 * round);
    }
}

/// Card #3288: an atomic at an address that is not a multiple of its size
/// faults and writes nothing, also where its page has an entry.
#[test]
fn an_atomic_that_is_not_aligned_faults_where_its_page_has_an_entry() {
    let mut machine = atomics(&[ldadd(1, 2, 0), HVC]);
    machine.map(VA, DATA | AF | NO_EXECUTE);
    machine.cpu.state.set_x(0, VA + 0x40);
    machine.cpu.state.set_x(1, 1);
    machine.run();
    assert!(machine.holds(EL1, true, VA));
    for offset in 1..8 {
        machine.cpu.taken = None;
        machine.cpu.state.set_x(0, VA + 0x40 + offset);
        machine.run();
        assert_eq!(machine.cpu.taken.expect("a fault").from, CODE);
        assert_eq!(machine.word(DATA + 0x40), 1);
        assert_eq!(machine.word(DATA + 0x48), 0);
    }
}

/// A CPU with the MMU off and the JIT on, with `words` at `RAM` and the
/// end word after them.
fn flat(words: &[u32]) -> Cpu<FlatMemory> {
    flat_of(0x4000, words)
}

/// `flat` with `bytes` bytes of memory.
fn flat_of(bytes: usize, words: &[u32]) -> Cpu<FlatMemory> {
    let mut data = vec![0u8; bytes];
    for index in 0..0x2000 / 4 {
        let word = words.get(index).copied().unwrap_or(HVC);
        data[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    let mut state = State::reset(RAM);
    state.system.regs[sysreg::reg::VBAR_EL1] = RAM + 0x1000;
    let mut cpu = Cpu::new(FlatMemory::new(RAM, data), state);
    cpu.set_jit(true).expect("the JIT starts");
    cpu.set_jit_counting(true);
    cpu
}

#[test]
fn k6_a_store_into_its_own_block_runs_the_new_code_with_the_jit_on() {
    // str w1, [x0] replaces the third instruction of its own block.
    let mut cpu = flat(&[0xb900_0001, 0x9100_0442, 0x9100_0463]);
    cpu.state.set_x(0, RAM + 8);
    cpu.state.set_x(1, 0x9100_0863);
    assert!(matches!(cpu.run(100), Stop::Hypercall { .. }));
    assert_eq!(cpu.taken, None);
    assert_eq!((cpu.state.x(2), cpu.state.x(3)), (1, 2));
    assert!(cpu.jit_counts().compiled_runs > 0);
}

#[test]
fn k6_a_loop_of_stores_into_data_keeps_its_blocks_with_the_jit_on() {
    // str x1, [x0], #8 ; subs x1, x1, #1 ; b.ne -8
    let mut cpu = flat(&[0xf800_8401, 0xf100_0421, 0x54ff_ffc1]);
    cpu.state.set_x(0, RAM + 0x2000);
    cpu.state.set_x(1, 100);
    assert!(matches!(cpu.run(u64::MAX), Stop::Hypercall { .. }));
    assert_eq!(cpu.taken, None);
    assert_eq!(cpu.translations, 2);
    let mut bytes = [0u8; 8];
    cpu.memory.read(RAM + 0x2000 + 99 * 8, &mut bytes).unwrap();
    assert_eq!(u64::from_le_bytes(bytes), 1);
    // One miss fills the page, and the other 99 stores hit.
    let counts = cpu.jit_counts();
    assert_eq!((counts.tlb_accesses, counts.tlb_misses), (100, 1));
    // A write from outside into the page of the code drops the blocks.
    cpu.memory.write(RAM + 0x800, &HVC.to_le_bytes()).unwrap();
    cpu.state.set_pc(RAM);
    cpu.state.set_x(1, 1);
    assert!(matches!(cpu.run(u64::MAX), Stop::Hypercall { .. }));
    assert_eq!(cpu.translations, 4);
}

/// macos-m1 card #3218: a data page 65,536 pages after a page of code has the
/// same bit in the filter of the pages of code. The load brings the page into
/// the TLB of the CPU, so that the first store finds it there. That store fills
/// the write table all the same, and the others hit.
#[test]
fn a_store_into_a_page_that_shares_a_filter_bit_with_code_fills_its_entry() {
    const FILTER: u64 = 1 << (16 + 12);
    // ldr x2, [x0] ; str x1, [x0], #8 ; subs x1, x1, #1 ; b.ne -8
    let mut cpu = flat_of(
        FILTER as usize + 0x1000,
        &[ldr(2, 0), 0xf800_8401, 0xf100_0421, 0x54ff_ffc1],
    );
    cpu.state.set_x(0, RAM + FILTER);
    cpu.state.set_x(1, 100);
    assert!(matches!(cpu.run(u64::MAX), Stop::Hypercall { .. }));
    assert_eq!(cpu.taken, None);
    let mut bytes = [0u8; 8];
    cpu.memory.read(RAM + FILTER + 99 * 8, &mut bytes).unwrap();
    assert_eq!(u64::from_le_bytes(bytes), 1);
    let counts = cpu.jit_counts();
    assert_eq!((counts.tlb_accesses, counts.tlb_misses), (101, 2));
}

/// H7a and H7b at 14 bits (phase-aarch64-v8x K3, card Y7): on `vmlab-v8.5`
/// with the 16K granule, the four 4K pages of one 16K page each fill an
/// entry of the TLB and of the fast TLB, and a `TLBI` that names the page,
/// by address in 4K units (K4) or as a range in 16K pages (N11), drops all
/// four from both. One that names the next 16K page drops none.
#[test]
fn a_tlbi_of_a_16k_page_empties_its_four_entries_from_both_tlbs() {
    // 48 bits in each half and the 16K granule: four levels, the first of
    // two entries (VA bit 47), then 11 bits a level.
    const VA16: u64 = 0x80_0012_4000;
    const GRANULE: u64 = 0x4000;
    let rvaae1 = 8 << 7 | 6 << 3 | 3;
    // TG 2 (16K), SCALE 0, NUM 0: two pages of 16K from the base.
    let range = |va: u64| 2 << 46 | (va >> 14);
    let cases: [(&str, u32, u64, bool); 5] = [
        (
            "TLBI VAAE1 of the third 4K page",
            asm::sys(op::TLBI_VAAE1, 4),
            (VA16 + 0x2000) >> 12,
            true,
        ),
        (
            "TLBI VAALE1 of the last 4K page",
            asm::sys(op::TLBI_VAALE1, 4),
            (VA16 + 0x3000) >> 12,
            true,
        ),
        (
            "TLBI RVAAE1 from the page",
            asm::sys(rvaae1, 4),
            range(VA16),
            true,
        ),
        (
            "TLBI VAAE1 of the next 16K page",
            asm::sys(op::TLBI_VAAE1, 4),
            (VA16 + GRANULE) >> 12,
            false,
        ),
        (
            "TLBI RVAAE1 from the next page",
            asm::sys(rvaae1, 4),
            range(VA16 + GRANULE),
            false,
        ),
    ];
    for (name, operation, argument, flushed) in cases {
        let words = [
            ldr(5, 0),
            ldr(5, 1),
            ldr(5, 2),
            ldr(5, 3),
            operation,
            asm::ISB,
            HVC,
        ];
        let mut data = vec![0u8; 0x10_0000];
        data[..words.len() * 4].copy_from_slice(&asm::bytes(&words));
        for word in data[0x1000..0x2000].as_chunks_mut::<4>().0 {
            *word = HVC.to_le_bytes();
        }
        // The tables, each 16K: level 0 at ROOT16, then one table a level
        // for the code, and one more a level below level 0 for the data.
        const ROOT16: u64 = RAM + 0x4_0000;
        let mut next = ROOT16 + GRANULE;
        let write = |data: &mut Vec<u8>, address: u64, value: u64| {
            let at = (address - RAM) as usize;
            data[at..at + 8].copy_from_slice(&value.to_le_bytes());
        };
        let mut map = |data: &mut Vec<u8>, va: u64, leaf: u64| {
            let mut table = ROOT16;
            for (shift, bits) in [(47, 1), (36, 11), (25, 11)] {
                let entry = table + ((va >> shift) & ((1 << bits) - 1)) * 8;
                let at = (entry - RAM) as usize;
                let found = u64::from_le_bytes(data[at..at + 8].try_into().unwrap());
                table = if found == 0 {
                    let table = next;
                    next += GRANULE;
                    write(data, entry, table | 3);
                    table
                } else {
                    found & 0x0000_ffff_ffff_c000
                };
            }
            let entry = table + ((va >> 14) & 0x7ff) * 8;
            write(data, entry, leaf | VALID_PAGE);
        };
        // The code and the vectors in one 16K page, the data in another.
        map(&mut data, CODE, CODE | AF | READ_ONLY);
        map(&mut data, VA16, DATA | AF | NOT_GLOBAL | NO_EXECUTE);
        let mut state = State::reset_as(CODE, &sysreg::V8_5);
        let regs = &mut state.system.regs;
        regs[sysreg::reg::VBAR_EL1] = VECTORS;
        regs[sysreg::reg::TTBR0_EL1] = ROOT16 | 1 << 48;
        regs[sysreg::reg::TTBR1_EL1] = ROOT16;
        // T0SZ and T1SZ 16, TG0 2 and TG1 1 (16K), IPS 40 bits, 16-bit ASID.
        regs[sysreg::reg::TCR_EL1] = 16 | 2 << 14 | 16 << 16 | 1 << 30 | 2 << 32 | 1 << 36;
        regs[sysreg::reg::MAIR_EL1] = 0x04ff;
        regs[sysreg::reg::SCTLR_EL1] |= sysreg::sctlr::M;
        state.refresh();
        let mut cpu = Cpu::new(FlatMemory::new(RAM, data), state);
        cpu.set_jit(true).expect("the JIT starts");
        cpu.set_jit_counting(true);
        for quarter in 0..4u64 {
            cpu.state
                .set_x(quarter as usize, VA16 + quarter * 0x1000 + 8);
        }
        cpu.state.set_x(4, argument);
        cpu.state.set_pc(CODE);
        for _ in 0..4 {
            cpu.step().unwrap();
        }
        assert_eq!(cpu.taken, None, "{name}");
        let holds = |cpu: &Cpu<FlatMemory>, va: u64| {
            cpu.fast_tlb()
                .expect("the JIT is on")
                .lookup(EL1, false, va, 8)
                .is_some()
        };
        for quarter in 0..4 {
            assert!(holds(&cpu, VA16 + quarter * 0x1000), "{name}: {quarter}");
        }
        let entries = cpu.tlb_entries();
        assert!(
            matches!(cpu.run(10), Stop::Hypercall { .. }),
            "{name}: {:?}",
            cpu.taken
        );
        assert_eq!(cpu.taken, None, "{name}");
        for quarter in 0..4 {
            assert_eq!(
                !holds(&cpu, VA16 + quarter * 0x1000),
                flushed,
                "{name}: {quarter}"
            );
        }
        let dropped = if flushed { 4 } else { 0 };
        assert_eq!(cpu.tlb_entries(), entries - dropped, "{name}");
    }
}
