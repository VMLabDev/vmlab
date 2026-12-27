//! `wkdmc` and `wkdmd` of the Apple M1 in the core (card #3485,
//! `src/wkdm.rs`): the words through the loop at EL2 with the MMU on, with
//! the JIT off and on. The form of the data has its tests in the module.

use vmlab_hv_tcg::{FlatMemory, Memory};
use vmlab_hv_tcg_aarch64::oracle::asm;
use vmlab_hv_tcg_aarch64::sysreg::{self, APPLE_M1_FIRESTORM, V8_5_EL2, reg};
use vmlab_hv_tcg_aarch64::wkdm::{self, PAGE, fuzzing};
use vmlab_hv_tcg_aarch64::{Cpu, State, Stop};

const RAM: u64 = 0x4000_0000;
const VECTORS: u64 = RAM + 0x1000;
const ROOT: u64 = RAM + 0x4000;
const SOURCE: u64 = RAM + 0x2_0000;
const TARGET: u64 = RAM + 0x2_8000;
/// A page of 16 KiB whose third part of 4 KiB has no translation.
const HOLED: u64 = RAM + 0x3_0000;
const NO_PAGE: u64 = HOLED + 0x2000;
/// One whose second part of 4 KiB is read-only.
const GUARDED: u64 = RAM + 0x3_4000;
const READ_ONLY: u64 = GUARDED + 0x1000;

const SMC: u32 = 0xd400_0003;
const HOST: u64 = sysreg::HCR_E2H | sysreg::HCR_TGE | sysreg::HCR_RW;
/// The page at x0 to the data at x1, and the data at x0 to the page at x1.
const COMPRESS: u32 = 0x0020_0820;
const EXPAND: u32 = 0x0020_0c20;
/// The program ran to its `SMC`.
const END: Option<u64> = None;
/// The vector of a synchronous exception from the same level.
const SAME: Option<u64> = Some(0x200);

struct Machine(Cpu<FlatMemory>);

impl Machine {
    fn new(words: &[u32], jit: bool) -> Self {
        let mut data = vec![0u8; 0x10_0000];
        data[..words.len() * 4].copy_from_slice(&asm::bytes(words));
        for word in data[0x1000..0x1800].as_chunks_mut::<4>().0 {
            *word = SMC.to_le_bytes();
        }
        let mut put = |at: u64, value: u64| {
            let at = (at - RAM) as usize;
            data[at..at + 8].copy_from_slice(&value.to_le_bytes());
        };
        // Three levels of tables down to 4K pages.
        put(ROOT, (ROOT + 0x1000) | 3);
        put(ROOT + 0x1000 + 8, (ROOT + 0x2000) | 3);
        put(ROOT + 0x2000, (ROOT + 0x3000) | 3);
        for page in 0..0x100 {
            let at = RAM + page * 0x1000;
            // The access flag and inner shareable.
            let leaf = at | 1 << 10 | 3 << 8 | 3;
            let leaf = match at {
                READ_ONLY => leaf | 1 << 7,
                NO_PAGE => 0,
                _ => leaf,
            };
            put(ROOT + 0x3000 + page * 8, leaf);
        }
        let mut state = State::reset_at_el2(RAM, &APPLE_M1_FIRESTORM);
        let regs = &mut state.system.regs;
        regs[reg::VBAR_EL2] = VECTORS;
        regs[reg::HCR_EL2] = HOST;
        regs[reg::TTBR0_EL2] = ROOT;
        regs[reg::TCR_EL2] = 16 | 16 << 16 | 2 << 30 | 2 << 32;
        regs[reg::MAIR_EL2] = 0xff;
        regs[reg::SCTLR_EL2] |= sysreg::sctlr::M;
        state.refresh();
        let mut cpu = Cpu::new(FlatMemory::new(RAM, data), state);
        cpu.set_jit(jit).expect("the JIT starts");
        Self(cpu)
    }

    /// Run with x0 and x1 to the end or to an exception: its vector.
    fn run(&mut self, x0: u64, x1: u64) -> Option<u64> {
        self.0.state.set_x(0, x0);
        self.0.state.set_x(1, x1);
        let Stop::Hypercall { pc, .. } = self.0.run(10_000) else {
            panic!("no end");
        };
        pc.checked_sub(VECTORS)
    }

    fn fault(&self) -> (u64, u64) {
        let regs = &self.0.state.system.regs;
        (regs[reg::ESR_EL2], regs[reg::FAR_EL2])
    }

    fn bytes(&mut self, at: u64, count: usize) -> Vec<u8> {
        let mut bytes = vec![0; count];
        self.0.memory.read(at, &mut bytes).unwrap();
        bytes
    }

    fn write(&mut self, at: u64, bytes: &[u8]) {
        self.0.memory.write(at, bytes).unwrap();
    }
}

fn compressed(page: &[u8; PAGE]) -> Vec<u8> {
    let mut data = [0; PAGE];
    let packed = wkdm::compress(page, &mut data);
    assert_ne!(packed.status, wkdm::FULL, "it gets smaller");
    data[..packed.bytes].to_vec()
}

/// How many bits are one, where the results have the number.
fn ones(page: &[u8; PAGE]) -> u64 {
    let count: u32 = page.iter().map(|byte| byte.count_ones()).sum();
    u64::from(count) << 32
}

#[test]
fn a_page_goes_out_and_comes_back() {
    let page = fuzzing::page();
    let data = compressed(&page);
    for jit in [false, true] {
        let mut machine = Machine::new(&[COMPRESS, SMC], jit);
        machine.write(SOURCE, &page);
        machine.write(TARGET, &[0xee; PAGE]);
        // The lower bits of both addresses are ignored.
        assert_eq!(machine.run(SOURCE + 0x3fff, TARGET + 63), END, "jit {jit}");
        assert_eq!(
            machine.0.state.x(0),
            ones(&page) | (data.len() as u64 / 64 - 1)
        );
        assert_eq!(machine.0.state.x(1), TARGET + 63);
        assert_eq!(machine.bytes(TARGET, data.len()), data);
        // Nothing after the data is written.
        let rest = PAGE - data.len();
        assert_eq!(
            machine.bytes(TARGET + data.len() as u64, rest),
            vec![0xee; rest]
        );

        let mut machine = Machine::new(&[EXPAND, SMC], jit);
        // The data is aligned to 64 bytes and not to a page.
        machine.write(SOURCE + 0x1fc0, &data);
        machine.write(TARGET, &[0xee; PAGE]);
        assert_eq!(machine.run(SOURCE + 0x1fc1, TARGET + 1), END, "jit {jit}");
        assert_eq!(machine.0.state.x(0), ones(&page));
        assert_eq!(machine.bytes(TARGET, PAGE), page);
        // The pages beside it are as they were.
        assert_eq!(machine.bytes(TARGET - 16, 16), [0; 16]);
        assert_eq!(machine.bytes(TARGET + PAGE as u64, 16), [0; 16]);
        let cpu = &machine.0;
        assert_eq!((cpu.pages_compressed, cpu.pages_expanded), (0, 1));
        assert_eq!(cpu.pages_refused, 0);
        assert!(cpu.unknown.is_empty());
    }
}

#[test]
fn what_does_not_get_smaller_and_wrong_data_say_so() {
    let mut noise = [0u8; PAGE];
    for (index, word) in noise.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        *word = (index as u32 + 1).wrapping_mul(0x9e37_79b1).to_le_bytes();
    }
    // The page goes out as it is, and wrong data gives a page of zeros.
    for (word, bytes, status, there, refused) in [
        (COMPRESS, noise, wkdm::FULL, noise, 1),
        (EXPAND, [0xff; PAGE], wkdm::WRONG, [0; PAGE], 1),
    ] {
        let mut machine = Machine::new(&[word, SMC], true);
        machine.write(SOURCE, &bytes);
        machine.write(TARGET, &[0xee; PAGE]);
        assert_eq!(machine.run(SOURCE, TARGET), END);
        assert_eq!(machine.0.state.x(0), status);
        assert_eq!(machine.bytes(TARGET, PAGE), there);
        assert_eq!(machine.0.pages_refused, refused);
    }
}

/// The abort is class 0x25, of a store with WnR (bit 6) too. A translation
/// fault at level 3 is 0x07, a permission fault there 0x0f.
#[test]
fn a_fault_names_its_address_and_changes_nothing() {
    let page = fuzzing::page();
    let data = compressed(&page);
    let length = data.len() as u64;
    assert!(length > 1024);
    for jit in [false, true] {
        // The page to compress has a hole.
        let mut machine = Machine::new(&[COMPRESS, SMC], jit);
        assert_eq!(machine.run(HOLED, TARGET), SAME);
        assert_eq!(machine.fault(), (0x9600_0007, NO_PAGE));
        assert_eq!(machine.0.state.x(0), HOLED);
        // The compressed data goes on into a page that takes no store.
        let mut machine = Machine::new(&[COMPRESS, SMC], jit);
        machine.write(SOURCE, &page);
        machine.write(READ_ONLY - 1024, &[0xee; 1024]);
        assert_eq!(machine.run(SOURCE, READ_ONLY - 1024), SAME);
        assert_eq!(machine.fault(), (0x9600_004f, READ_ONLY));
        assert_eq!(machine.bytes(READ_ONLY - 1024, 1024), [0xee; 1024]);
        // The data to expand goes on into the hole, and then ends before it.
        for (before, end) in [(1024, SAME), (length, END)] {
            let mut machine = Machine::new(&[EXPAND, SMC], jit);
            machine.write(NO_PAGE - before, &data[..data.len().min(before as usize)]);
            assert_eq!(machine.run(NO_PAGE - before, TARGET), end);
            if end == SAME {
                assert_eq!(machine.fault(), (0x9600_0007, NO_PAGE));
            }
        }
        // The page to expand into takes no store in its second part.
        let mut machine = Machine::new(&[EXPAND, SMC], jit);
        machine.write(SOURCE, &data);
        machine.write(GUARDED, &[0xee; 0x1000]);
        assert_eq!(machine.run(SOURCE, GUARDED), SAME);
        assert_eq!(machine.fault(), (0x9600_004f, READ_ONLY));
        assert_eq!(machine.bytes(GUARDED, 0x1000), [0xee; 0x1000]);
        assert_eq!(machine.0.pages_expanded, 0);
    }
}

#[test]
fn a_page_of_code_that_ran_is_seen_after_it_is_expanded() {
    // movz x3, #1 ; ret. The program calls it, expands the page that holds
    // it with another number, and calls it again.
    const RET: u32 = 0xd65f_03c0;
    const BLR_X2: u32 = 0xd63f_0040;
    const MOV_X4_X3: u32 = 0xaa03_03e4;
    let mut page = [0; PAGE];
    page[0x2000..0x2008].copy_from_slice(&asm::bytes(&[asm::movz(3, 2, 0), RET]));
    for jit in [false, true] {
        let mut machine = Machine::new(&[BLR_X2, MOV_X4_X3, EXPAND, BLR_X2, SMC], jit);
        let code = TARGET + 0x2000;
        machine.write(code, &asm::bytes(&[asm::movz(3, 1, 0), RET]));
        machine.write(SOURCE, &compressed(&page));
        machine.0.state.set_x(2, code);
        assert_eq!(machine.run(SOURCE, TARGET), END);
        assert_eq!((machine.0.state.x(4), machine.0.state.x(3)), (1, 2));
    }
}

#[test]
fn another_cpu_model_and_the_levels_below_el2_have_no_such_instruction() {
    for word in [COMPRESS, EXPAND] {
        let mut machine = Machine::new(&[word], false);
        let mut state = State::reset_at_el2(RAM, &V8_5_EL2);
        state.system.regs[reg::VBAR_EL2] = VECTORS;
        state.system.regs[reg::HCR_EL2] = HOST;
        state.refresh();
        machine.0.replace_state(state);
        assert_eq!(machine.run(SOURCE, TARGET), SAME);
        assert_eq!(machine.fault().0, 0x0200_0000);
        let names: Vec<_> = machine.0.unknown.iter().map(ToString::to_string).collect();
        assert_eq!(names, [format!("undefined instruction {word:08x}")]);

        // EL1, with its MMU off.
        let mut machine = Machine::new(&[word], false);
        let mut state = machine.0.state.clone();
        state.system.regs[reg::HCR_EL2] = sysreg::HCR_RW;
        state.system.regs[reg::VBAR_EL1] = VECTORS;
        assert!(state.set_cpsr(0x3c5));
        state.refresh();
        machine.0.replace_state(state);
        assert_eq!(machine.run(SOURCE, TARGET), SAME);
        assert_eq!(machine.0.state.system.regs[reg::ESR_EL1], 0x0200_0000);

        // EL0, whose pages the kernel opened to it.
        let mut machine = Machine::new(&[word], false);
        let leaf = RAM | 1 << 10 | 3 << 8 | 1 << 6 | 3;
        machine.write(ROOT + 0x3000, &leaf.to_le_bytes());
        let mut state = machine.0.state.clone();
        assert!(state.set_cpsr(0x3c0));
        state.refresh();
        machine.0.replace_state(state);
        assert_eq!(machine.run(SOURCE, TARGET), Some(0x400));
        assert_eq!(machine.fault().0, 0x0200_0000);
    }
}
