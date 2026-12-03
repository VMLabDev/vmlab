//! The drop rules of the fast TLB and the jump cache of the JIT forms
//! (phase 3c card C3, `hv/docs/plans/phase-3c-riscv64-speed/DESIGN.md` H2).
//! Each test runs the same steps on a hart with the JIT and on one without,
//! asserts that both see the same values and the same traps, and checks the
//! counts of the JIT for what it kept and what it dropped. A step is one
//! snippet that ends at an `ecall`, which `trap_exits` returns; between two
//! steps the test changes the privilege, `satp` or `mstatus` as a trap or a
//! CSR write would, and the next run of compiled code follows it (`settle`).
use vmlab_hv_tcg::FlatMemory;
use vmlab_hv_tcg_rv64::decode::Mnemonic::*;
use vmlab_hv_tcg_rv64::oracle::stream::encode;
use vmlab_hv_tcg_rv64::{Cpu, Exception, Exit, JitCounts, Privilege, Trap};

const BASE: u64 = 0x8000_0000;
const ECALL: u32 = 0x0000_0073;

/// `sfence.vma rs1, rs2`.
const fn sfence(rs1: u32, rs2: u32) -> u32 {
    0x1200_0073 | rs2 << 20 | rs1 << 15
}

// The snippets of S-mode and M-mode, in the identity gigapage of the code.
const LOAD: u64 = BASE;
const STORE: u64 = BASE + 0x08;
const FENCE_PAGE: u64 = BASE + 0x10;
const FENCE_SPACE: u64 = BASE + 0x18;
const FENCE_ALL: u64 = BASE + 0x20;
/// The load of U-mode, in a page of U-mode (`UCODE`).
const USER_LOAD: u64 = 0x4000_2000;

// The physical pages.
const ROOT: u64 = BASE + 0x1_0000;
const L1: u64 = BASE + 0x1_1000;
const L0: u64 = BASE + 0x1_2000;
const ROOT2: u64 = BASE + 0x1_3000;
const L1_2: u64 = BASE + 0x1_4000;
const L0_2: u64 = BASE + 0x1_5000;
const FIRST: u64 = BASE + 0x2_0000;
const SECOND: u64 = BASE + 0x2_1000;
const KERNEL: u64 = BASE + 0x2_2000;
const DATA: u64 = BASE + 0x2_3000;
const EXEC: u64 = BASE + 0x2_4000;
const OTHER: u64 = BASE + 0x2_5000;
const MEGA: u64 = BASE + 0x20_0000;

// The virtual pages, each a 4 KiB leaf of `L0` but `VM`, a 2 MiB leaf of
// `L1`.
const VA: u64 = 0x4000_0000;
const VB: u64 = 0x4000_1000;
const VD: u64 = 0x4000_3000;
const VE: u64 = 0x4000_4000;
const VK: u64 = 0x4000_5000;
const VM: u64 = 0x4020_0000;

const V: u64 = 1;
const R: u64 = 2;
const W: u64 = 4;
const X: u64 = 8;
const U: u64 = 0x10;
const AD: u64 = 0xc0;

fn pte(page: u64, flags: u64) -> u64 {
    page >> 12 << 10 | flags | V
}

fn insn(m: vmlab_hv_tcg_rv64::decode::Mnemonic, rd: u8, rs1: u8, rs2: u8, imm: i64) -> u32 {
    encode(m, rd, rs1, rs2, imm).expect("an encoding")
}

/// A hart in S-mode under Sv39 with ASID 1, PMP open, and the memory of
/// the layout above.
fn hart(jit: bool) -> Cpu<FlatMemory> {
    let mut data = vec![0u8; 0x40_0000];
    let mut put = |address: u64, value: u64| {
        let at = (address - BASE) as usize;
        data[at..at + 8].copy_from_slice(&value.to_le_bytes());
    };
    let words = |put: &mut dyn FnMut(u64, u64), at: u64, words: [u32; 2]| {
        put(at, u64::from(words[0]) | u64::from(words[1]) << 32);
    };
    let load = [insn(Ld, 10, 5, 0, 0), ECALL];
    words(&mut put, LOAD, load);
    words(&mut put, STORE, [insn(Sd, 0, 8, 7, 0), ECALL]);
    words(&mut put, FENCE_PAGE, [sfence(9, 0), ECALL]);
    words(&mut put, FENCE_SPACE, [sfence(0, 9), ECALL]);
    words(&mut put, FENCE_ALL, [sfence(0, 0), ECALL]);
    words(&mut put, BASE + 0x3000, load);
    for (root, l1, l0) in [(ROOT, L1, L0), (ROOT2, L1_2, L0_2)] {
        put(root + 2 * 8, pte(BASE, R | W | X | AD));
        put(root + 8, pte(l1, 0));
        put(l1, pte(l0, 0));
        put(l1 + 8, pte(MEGA, R | W | AD));
        put(l0 + 8, pte(OTHER, R | W | AD));
        put(l0 + 2 * 8, pte(BASE + 0x3000, R | X | U | AD));
        put(l0 + 3 * 8, pte(DATA, R | W | U | AD));
        put(l0 + 4 * 8, pte(EXEC, X | AD));
        put(l0 + 5 * 8, pte(KERNEL, R | W | AD));
    }
    // The second root maps `VA` to the second page.
    put(L0, pte(FIRST, R | W | AD));
    put(L0_2, pte(SECOND, R | W | AD));
    for (page, value) in [
        (FIRST, 0x1111),
        (SECOND, 0x2222),
        (MEGA + 0x1000, 0x3333),
        (BASE + 0x1000, 0x4444),
        (KERNEL, 0x5555),
        (DATA, 0x6666),
        (EXEC, 0x7777),
        (OTHER, 0x8888),
    ] {
        put(page, value);
    }
    let mut cpu = Cpu::new(FlatMemory::new(BASE, data));
    cpu.set_jit(jit);
    cpu.trap_exits = true;
    cpu.state.privilege = Privilege::Supervisor;
    cpu.state.csr.pmpcfg[0] = 3 << 3 | 7;
    cpu.state.csr.pmpaddr[0] = u64::MAX >> 10;
    cpu.state.csr.satp = satp(1, ROOT);
    cpu
}

fn satp(asid: u64, root: u64) -> u64 {
    8 << 60 | asid << 44 | root >> 12
}

/// What a step saw: how it ended and `x10`.
type Seen = (Exit, u64);

/// The steps of one test on one hart.
struct Steps {
    cpu: Cpu<FlatMemory>,
    seen: Vec<Seen>,
}

impl Steps {
    fn run(&mut self, pc: u64, registers: &[(usize, u64)]) -> Seen {
        self.cpu.state.pc = pc;
        self.cpu.state.x[10] = 0;
        for &(register, value) in registers {
            self.cpu.state.x[register] = value;
        }
        let seen = (self.cpu.run(100), self.cpu.state.x[10]);
        self.seen.push(seen);
        seen
    }

    /// A load of `va` at the privilege of now.
    fn load(&mut self, va: u64) -> Seen {
        let pc = if self.cpu.state.privilege == Privilege::User {
            USER_LOAD
        } else {
            LOAD
        };
        self.run(pc, &[(5, va)])
    }

    /// Point the 4 KiB leaf `index` of `L0` at `page`.
    fn remap(&mut self, index: u64, page: u64) {
        self.run(STORE, &[(8, L0 + index * 8), (7, pte(page, R | W | AD))]);
    }

    fn counts(&self) -> JitCounts {
        self.cpu.jit_counts()
    }
}

/// Run `steps` on a hart with the JIT and on one without: they see the
/// same, and the state of the two is the same at the end. The hart with the
/// JIT, for its counts.
fn both(steps: impl Fn(&mut Steps)) -> Steps {
    let [interpreted, compiled] = [false, true].map(|jit| {
        let mut run = Steps {
            cpu: hart(jit),
            seen: Vec::new(),
        };
        steps(&mut run);
        run
    });
    assert_eq!(compiled.seen, interpreted.seen);
    assert_eq!(compiled.cpu.state, interpreted.cpu.state);
    assert!(compiled.counts().fills > 0, "{:?}", compiled.counts());
    compiled
}

fn call(privilege: Privilege) -> Exit {
    let cause = match privilege {
        Privilege::User => Exception::UserCall,
        Privilege::Supervisor => Exception::SupervisorCall,
        Privilege::Machine => Exception::MachineCall,
    };
    Exit::Trap(Trap::new(cause, 0))
}

fn value(value: u64) -> Seen {
    (call(Privilege::Supervisor), value)
}

#[test]
fn an_sfence_of_a_page_drops_that_page_and_keeps_the_others() {
    let steps = both(|steps| {
        assert_eq!(steps.load(VA), value(0x1111));
        assert_eq!(steps.load(VB), value(0x8888));
        let misses = steps.counts().misses;
        steps.remap(0, SECOND);
        steps.run(FENCE_PAGE, &[(9, VA + 0x123)]);
        assert_eq!(steps.load(VA), value(0x2222));
        assert_eq!(steps.load(VB), value(0x8888));
        if steps.cpu.jit_counts().runs > 0 {
            // The store into the PTE missed (no entry for the tables), the
            // new `VA` missed, and `VB` hit.
            assert_eq!(steps.counts().misses, misses + 2, "{:?}", steps.counts());
        }
    });
    let counts = steps.counts();
    assert_eq!(
        (counts.drops_page, counts.drops_epoch, counts.drops_level),
        (1, 0, 0),
        "{counts:?}"
    );
    // The page is not in the gigapage of the code: only its entries of the
    // jump cache went, and the cache was emptied once, at the first run.
    assert_eq!(
        (counts.jump_pages, counts.jump_clears),
        (1, 1),
        "{counts:?}"
    );
}

#[test]
fn an_sfence_of_a_page_of_a_megapage_drops_every_page_of_the_megapage() {
    // DESIGN.md R3: the entry of `VM + 0x1000` came from a 2 MiB mapping,
    // and an invalidation of another page of it names it too.
    let steps = both(|steps| {
        assert_eq!(steps.load(VM + 0x1000), value(0x3333));
        // The leaf of `L1` now maps the first 2 MiB of the memory.
        steps.run(STORE, &[(8, L1 + 8), (7, pte(BASE, R | W | AD))]);
        steps.run(FENCE_PAGE, &[(9, VM + 0x5000)]);
        assert_eq!(steps.load(VM + 0x1000), value(0x4444));
    });
    assert_eq!(steps.counts().drops_page, 1, "{:?}", steps.counts());
}

#[test]
fn an_sfence_in_the_mapping_that_code_was_fetched_through_empties_the_jump_cache() {
    let steps = both(|steps| {
        assert_eq!(steps.load(VA), value(0x1111));
        steps.run(FENCE_PAGE, &[(9, BASE + 0x10_0000)]);
        assert_eq!(steps.load(VA), value(0x1111));
    });
    let counts = steps.counts();
    assert_eq!(
        (counts.drops_page, counts.jump_pages, counts.jump_clears),
        (1, 0, 2),
        "{counts:?}"
    );
}

#[test]
fn a_new_asid_keeps_the_set_of_the_old_one_and_an_sfence_of_an_asid_drops_only_its_own() {
    let steps = both(|steps| {
        assert_eq!(steps.load(VA), value(0x1111));
        steps.cpu.state.csr.satp = satp(2, ROOT);
        assert_eq!(steps.load(VA), value(0x1111));
        steps.cpu.state.csr.satp = satp(1, ROOT);
        let misses = steps.counts().misses;
        assert_eq!(steps.load(VA), value(0x1111));
        if steps.cpu.jit_counts().runs > 0 {
            assert_eq!(steps.counts().misses, misses, "the set of ASID 1 kept VA");
        }
        // An sfence of ASID 2 keeps the entries of ASID 1.
        steps.run(FENCE_SPACE, &[(9, 2)]);
        let misses = steps.counts().misses;
        assert_eq!(steps.load(VA), value(0x1111));
        if steps.cpu.jit_counts().runs > 0 {
            assert_eq!(steps.counts().misses, misses, "an sfence of ASID 2 kept VA");
        }
        // One of ASID 1 drops them.
        steps.remap(0, SECOND);
        steps.run(FENCE_SPACE, &[(9, 1)]);
        assert_eq!(steps.load(VA), value(0x2222));
    });
    let counts = steps.counts();
    assert_eq!(
        (counts.switches, counts.drops_space, counts.drops_satp),
        (2, 2, 0),
        "{counts:?}"
    );
}

#[test]
fn a_new_root_under_the_same_asid_drops_the_entries_that_are_not_global() {
    // The TLB of `mmu` keeps the entry of `VA` until an sfence, as the
    // architecture allows: the hart with the JIT sees what it sees.
    let steps = both(|steps| {
        assert_eq!(steps.load(VA), value(0x1111));
        steps.cpu.state.csr.satp = satp(1, ROOT2);
        steps.load(VA);
        steps.run(FENCE_ALL, &[]);
        assert_eq!(steps.load(VA), value(0x2222));
    });
    let counts = steps.counts();
    assert_eq!(
        (counts.drops_satp, counts.drops_epoch),
        (1, 1),
        "{counts:?}"
    );
}

#[test]
fn a_change_between_bare_and_a_translation_drops_everything() {
    let steps = both(|steps| {
        assert_eq!(steps.load(VA), value(0x1111));
        // Bare: `VA` is no memory.
        steps.cpu.state.csr.satp = 0;
        assert_eq!(
            steps.load(VA),
            (Exit::Trap(Trap::new(Exception::LoadAccess, VA)), 0)
        );
        steps.cpu.state.csr.satp = satp(1, ROOT);
        assert_eq!(steps.load(VA), value(0x1111));
    });
    assert_eq!(steps.counts().drops_satp, 2, "{:?}", steps.counts());
}

#[test]
fn a_change_of_level_keeps_the_entries_of_both_levels() {
    let user = (call(Privilege::User), 0x6666);
    let steps = both(|steps| {
        let mut misses = 0;
        for round in 0..3 {
            steps.cpu.state.privilege = Privilege::Supervisor;
            assert_eq!(steps.load(VK), value(0x5555));
            steps.cpu.state.privilege = Privilege::User;
            assert_eq!(steps.load(VD), user);
            if steps.cpu.jit_counts().runs > 0 {
                let now = steps.counts().misses;
                if round > 0 {
                    assert_eq!(now, misses, "round {round}: both levels kept");
                }
                misses = now;
            }
        }
    });
    assert_eq!(steps.counts().drops_level, 0, "{:?}", steps.counts());
}

#[test]
fn a_change_between_s_and_m_drops_the_upper_level() {
    let steps = both(|steps| {
        steps.cpu.state.privilege = Privilege::User;
        steps.load(VD);
        steps.cpu.state.privilege = Privilege::Supervisor;
        assert_eq!(steps.load(VA), value(0x1111));
        // M-mode is bare: `VA` is no memory, whatever S-mode filled.
        steps.cpu.state.privilege = Privilege::Machine;
        assert_eq!(
            steps.load(VA),
            (Exit::Trap(Trap::new(Exception::LoadAccess, VA)), 0)
        );
        assert_eq!(steps.load(FIRST), (call(Privilege::Machine), 0x1111));
        steps.cpu.state.privilege = Privilege::Supervisor;
        assert_eq!(steps.load(VA), value(0x1111));
        // The lower level kept its entry.
        steps.cpu.state.privilege = Privilege::User;
        let misses = steps.counts().misses;
        assert_eq!(steps.load(VD), (call(Privilege::User), 0x6666));
        if steps.cpu.jit_counts().runs > 0 {
            assert_eq!(steps.counts().misses, misses, "U-mode kept its entry");
        }
    });
    assert_eq!(steps.counts().drops_level, 2, "{:?}", steps.counts());
}

#[test]
fn clearing_sum_drops_the_pages_of_u_mode_that_s_mode_reached_under_it() {
    const SUM: u64 = 1 << 18;
    let steps = both(|steps| {
        assert_eq!(steps.load(VK), value(0x5555));
        steps.cpu.state.mstatus |= SUM;
        assert_eq!(steps.load(VD), value(0x6666));
        steps.cpu.state.mstatus &= !SUM;
        assert_eq!(
            steps.load(VD),
            (Exit::Trap(Trap::new(Exception::LoadPage, VD)), 0)
        );
        // The page of S-mode stays.
        let misses = steps.counts().misses;
        assert_eq!(steps.load(VK), value(0x5555));
        if steps.cpu.jit_counts().runs > 0 {
            assert_eq!(steps.counts().misses, misses, "S-mode kept its page");
        }
    });
    let counts = steps.counts();
    assert_eq!((counts.drops_sum, counts.drops_level), (1, 0), "{counts:?}");
}

#[test]
fn a_change_of_mxr_drops_the_level() {
    const MXR: u64 = 1 << 19;
    let steps = both(|steps| {
        steps.cpu.state.mstatus |= MXR;
        assert_eq!(steps.load(VE), value(0x7777));
        steps.cpu.state.mstatus &= !MXR;
        assert_eq!(
            steps.load(VE),
            (Exit::Trap(Trap::new(Exception::LoadPage, VE)), 0)
        );
    });
    assert_eq!(steps.counts().drops_level, 1, "{:?}", steps.counts());
}
