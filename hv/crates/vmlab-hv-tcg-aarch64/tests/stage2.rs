//! Stage 2 and the traps of a hypervisor in the core (card Z20 of phase
//! asahi, E9 of `hv/docs/plans/phase-asahi/DESIGN.md`): a guest at EL1 under
//! `vmlab-v8.5-el2` with HCR_EL2.VM set, its stage 2 walk, the faults of
//! stage 2 that EL2 takes with HPFAR_EL2 and the syndrome of the access,
//! the trap bits of HCR_EL2, MDCR_EL2, CPTR_EL2 and CNTHCTL_EL2, the virtual
//! interrupts, CNTVOFF_EL2, VPIDR_EL2 and VMPIDR_EL2, the TLB of a guest
//! and the address translation instructions through both stages. Every
//! test that runs code runs with the JIT off and on.
//!
//! What a test expects is general knowledge of the architecture's public
//! descriptor and register layouts. The lockstep group `el2-s2` checks the
//! same against QEMU's `max` as a running leader.

use vmlab_hv_tcg::{FlatMemory, Memory};
use vmlab_hv_tcg_aarch64::mmu::{self, Kind, Regime};
use vmlab_hv_tcg_aarch64::oracle::asm;
use vmlab_hv_tcg_aarch64::sysreg::{self, V8_5_EL2, reg};
use vmlab_hv_tcg_aarch64::timer::Clock;
use vmlab_hv_tcg_aarch64::{Cpu, State, Stop};

const RAM: u64 = 0x4000_0000;
const CODE: u64 = RAM;
const VECTORS: u64 = RAM + 0x1000;
/// The tables of stage 2: the first level (4 entries), the second, the
/// third for the first 2 MiB of the RAM.
const S2_ROOT: u64 = RAM + 0x8000;
const S2_L2: u64 = RAM + 0x9000;
const S2_L3: u64 = RAM + 0xa000;
/// The tables of stage 1, where a test turns it on.
const S1_ROOT: u64 = RAM + 0xc000;
const DATA: u64 = RAM + 0x2_0000;
const OTHER: u64 = RAM + 0x2_1000;
/// An IPA that stage 2 maps to `OTHER`.
const ALIAS: u64 = RAM + 0x3_0000;
/// An IPA that stage 2 does not map.
const HOLE: u64 = RAM + 0x4_0000;
/// An IPA that stage 2 maps for reading only.
const READ_ONLY: u64 = RAM + 0x5_0000;

/// `SMC #0`: the machine call that ends a run, after the code and in every
/// entry of the vector table, which EL1 and EL2 share.
const SMC: u32 = 0xd400_0003;
/// E2H, RW and VM: a guest at EL1 under stage 2.
const GUEST: u64 = sysreg::HCR_E2H | sysreg::HCR_RW | sysreg::HCR_VM;
/// VTCR_EL2: T0SZ 32, SL0 1 (the first level is 1), the 4K granule, PS 40
/// bits, and bit 31.
const VTCR: u64 = 32 | 1 << 6 | 2 << 16 | 1 << 31;

/// A descriptor of a page of stage 2: Normal memory, the access flag, and
/// S2AP.
const fn s2_page(pa: u64, read: bool, write: bool) -> u64 {
    pa | 0b1111 << 2 | (read as u64) << 6 | (write as u64) << 7 | 1 << 10 | 3
}

fn encoding(name: &str) -> u16 {
    sysreg::ROWS[sysreg::index(name)].encoding
}

fn ldr(rt: u32, rn: u32) -> u32 {
    0xf940_0000 | rn << 5 | rt
}

fn str_(rt: u32, rn: u32) -> u32 {
    0xf900_0000 | rn << 5 | rt
}

struct Machine {
    cpu: Cpu<FlatMemory>,
}

impl Machine {
    /// A CPU of `vmlab-v8.5-el2` at EL1 with HCR_EL2 `hcr`, `words` at
    /// `CODE` and the call after them, the vector tables at `VECTORS`, and
    /// stage 2 mapping the code, the vectors, the tables and the pages of
    /// the data as identity, `ALIAS` to `OTHER` and `READ_ONLY` for
    /// reading. Stage 1 is off.
    fn new(hcr: u64, words: &[u32], jit: bool) -> Self {
        let mut data = vec![0u8; 0x10_0000];
        let mut code = words.to_vec();
        code.push(SMC);
        data[..code.len() * 4].copy_from_slice(&asm::bytes(&code));
        for word in data[0x1000..0x1800].as_chunks_mut::<4>().0 {
            *word = SMC.to_le_bytes();
        }
        let mut memory = FlatMemory::new(RAM, data);
        let mut put = |at: u64, value: u64| memory.write(at, &value.to_le_bytes()).unwrap();
        // The first level resolves the bits 31 and 30: the RAM is entry 1.
        put(S2_ROOT + 8, S2_L2 | 3);
        put(S2_L2, S2_L3 | 3);
        let l3 = |ipa: u64| S2_L3 + ((ipa >> 12) & 0x1ff) * 8;
        for page in [CODE, VECTORS, S2_ROOT, S2_L2, S2_L3, S1_ROOT, DATA, OTHER] {
            put(l3(page), s2_page(page, true, true));
        }
        for page in 1..8 {
            let at = S1_ROOT + page * 0x1000;
            put(l3(at), s2_page(at, true, true));
        }
        put(l3(ALIAS), s2_page(OTHER, true, true));
        put(l3(READ_ONLY), s2_page(READ_ONLY, true, false));
        let mut state = State::reset_at_el2(CODE, &V8_5_EL2);
        let regs = &mut state.system.regs;
        regs[reg::VBAR_EL1] = VECTORS;
        regs[reg::VBAR_EL2] = VECTORS;
        regs[reg::HCR_EL2] = hcr | sysreg::HCR_E2H;
        regs[reg::VTCR_EL2] = VTCR;
        regs[reg::VTTBR_EL2] = S2_ROOT | 7 << 48;
        // The counters and timers of EL1 do not trap.
        regs[reg::CNTHCTL_EL2] = 3 << 10;
        regs[reg::CPACR_EL1] = 3 << 20;
        regs[reg::CPTR_EL2] = 3 << 20;
        assert!(state.set_cpsr(0x3c5));
        let mut cpu = Cpu::new(memory, state);
        cpu.clock = Clock::Manual(1000);
        if jit {
            cpu.set_jit(true).expect("the JIT starts");
        }
        Self { cpu }
    }

    fn put(&mut self, address: u64, value: u64) {
        self.cpu
            .memory
            .write(address, &value.to_le_bytes())
            .unwrap();
    }

    fn word(&mut self, address: u64) -> u64 {
        let mut bytes = [0u8; 8];
        self.cpu.memory.read(address, &mut bytes).unwrap();
        u64::from_le_bytes(bytes)
    }

    /// Run until a call: the offset in the vector table of the exception
    /// that ended it with the level that took it, or `None` for the call at
    /// the end of the code.
    fn run(&mut self) -> Option<(u64, u8)> {
        self.cpu.taken = None;
        let stop = self.cpu.run(1000);
        let Stop::Hypercall { pc, .. } = stop else {
            panic!("{stop:?}");
        };
        (VECTORS..VECTORS + 0x800)
            .contains(&pc)
            .then(|| (pc - VECTORS, self.cpu.state.context.el))
    }

    fn regs(&self) -> &[u64] {
        &self.cpu.state.system.regs
    }
}

/// HPFAR_EL2 of a fault at `ipa`.
fn hpfar(ipa: u64) -> u64 {
    (ipa >> 12) << 4
}

#[test]
fn stage_2_translates_the_loads_stores_and_fetches_of_a_guest() {
    for jit in [false, true] {
        let mut words = asm::load(0, DATA).to_vec();
        words.extend(asm::load(1, ALIAS));
        words.extend([ldr(2, 0), ldr(3, 1), asm::add(3, 3, 1), str_(3, 1)]);
        let mut machine = Machine::new(GUEST, &words, jit);
        machine.put(DATA, 0x1111);
        machine.put(OTHER, 0x2222);
        assert_eq!(machine.run(), None, "jit {jit}");
        let state = &machine.cpu.state;
        assert_eq!((state.x(2), state.x(3)), (0x1111, 0x2223), "jit {jit}");
        assert_eq!(machine.word(OTHER), 0x2223);
        assert_eq!(machine.cpu.state.context.el, 1);
    }
}

#[test]
fn a_fault_of_stage_2_goes_to_el2_with_the_ipa_and_the_access() {
    for jit in [false, true] {
        // ldr x4, [x0, #8]: an unmapped IPA, from a lower level, the access
        // described: ISV, SAS 3 (8 bytes), SRT 4, SF, a translation fault
        // of level 3.
        let mut words = asm::load(0, HOLE).to_vec();
        words.push(0xf940_0404);
        let mut machine = Machine::new(GUEST, &words, jit);
        let at = CODE + 4 * (words.len() as u64 - 1);
        assert_eq!(machine.run(), Some((0x400, 2)), "jit {jit}");
        let regs = machine.regs();
        assert_eq!(
            regs[reg::ESR_EL2],
            0x9200_0000 | 1 << 24 | 3 << 22 | 4 << 16 | 1 << 15 | 0x07
        );
        assert_eq!(regs[reg::FAR_EL2], HOLE + 8);
        assert_eq!(regs[reg::HPFAR_EL2], hpfar(HOLE + 8));
        assert_eq!(regs[reg::ELR_EL2], at);
        assert_eq!(regs[reg::SPSR_EL2], 0x3c5);
        // EL1's own registers are untouched.
        assert_eq!(regs[reg::ESR_EL1], 0);
        // A write of a page that stage 2 maps for reading: a permission
        // fault of level 3, WnR, a word of 4 bytes (SAS 2, not SF).
        let mut words = asm::load(0, READ_ONLY).to_vec();
        words.push(0xb900_0005); // str w5, [x0]
        let mut machine = Machine::new(GUEST, &words, jit);
        assert_eq!(machine.run(), Some((0x400, 2)), "jit {jit}");
        assert_eq!(
            machine.regs()[reg::ESR_EL2],
            0x9200_0000 | 1 << 24 | 2 << 22 | 5 << 16 | 1 << 6 | 0x0f
        );
        assert_eq!(machine.regs()[reg::HPFAR_EL2], hpfar(READ_ONLY));
        // A pair has no syndrome of its access: ISV clear.
        let mut words = asm::load(0, HOLE).to_vec();
        words.push(0xa940_0801); // ldp x1, x2, [x0]
        let mut machine = Machine::new(GUEST, &words, jit);
        assert_eq!(machine.run(), Some((0x400, 2)), "jit {jit}");
        assert_eq!(machine.regs()[reg::ESR_EL2], 0x9200_0007);
    }
}

#[test]
fn an_instruction_fetch_that_stage_2_does_not_map_goes_to_el2() {
    for jit in [false, true] {
        let mut words = asm::load(0, HOLE).to_vec();
        words.push(asm::br(0));
        let mut machine = Machine::new(GUEST, &words, jit);
        assert_eq!(machine.run(), Some((0x400, 2)), "jit {jit}");
        let regs = machine.regs();
        assert_eq!(regs[reg::ESR_EL2], 0x8200_0007);
        assert_eq!(regs[reg::FAR_EL2], HOLE);
        assert_eq!(regs[reg::HPFAR_EL2], hpfar(HOLE));
        assert_eq!(regs[reg::ELR_EL2], HOLE);
    }
}

/// Stage 1 on: a 4K walk from `S1_ROOT` of a 39-bit space, the code, the
/// vectors and the data mapped as identity at level 3, `va` mapped to `ipa`
/// with the access bits `ap`.
fn stage_1(machine: &mut Machine, va: u64, ipa: u64, ap: u64) {
    let mut next = S1_ROOT + 0x1000;
    let mut map = |machine: &mut Machine, va: u64, leaf: u64| {
        let mut table = S1_ROOT;
        for level in 1..3 {
            let entry = table + ((va >> (39 - 9 * level)) & 0x1ff) * 8;
            let mut found = machine.word(entry) & 0x0000_ffff_ffff_f000;
            if found == 0 {
                found = next;
                next += 0x1000;
                machine.put(entry, found | 3);
            }
            table = found;
        }
        machine.put(table + ((va >> 12) & 0x1ff) * 8, leaf | 1 << 10 | 3);
    };
    map(machine, CODE, CODE | 1 << 7);
    map(machine, VECTORS, VECTORS | 1 << 7);
    map(machine, va, ipa | ap);
    let regs = &mut machine.cpu.state.system.regs;
    regs[reg::TTBR0_EL1] = S1_ROOT;
    regs[reg::TCR_EL1] = 25 | 25 << 16 | 2 << 30 | 2 << 32 | 1 << 23;
    regs[reg::MAIR_EL1] = 0xff;
    regs[reg::SCTLR_EL1] |= sysreg::sctlr::M;
    machine.cpu.state.refresh();
    machine.cpu.replace_state(machine.cpu.state.clone());
}

#[test]
fn stage_1_reads_its_descriptors_through_stage_2_and_its_faults_come_first() {
    const VA: u64 = 0x10_0000;
    for jit in [false, true] {
        // A load through both stages.
        let mut words = asm::load(0, VA).to_vec();
        words.push(ldr(1, 0));
        let mut machine = Machine::new(GUEST, &words, jit);
        stage_1(&mut machine, VA, ALIAS, 0);
        machine.put(OTHER, 0x3333);
        assert_eq!(machine.run(), None, "jit {jit}");
        assert_eq!(machine.cpu.state.x(1), 0x3333);
        // A descriptor of stage 1 at an IPA that stage 2 does not map: a
        // fault of stage 2 on the walk of stage 1 (S1PTW), at the IPA of
        // the table, for the VA of the access.
        let mut machine = Machine::new(GUEST, &words, jit);
        stage_1(&mut machine, VA, ALIAS, 0);
        let entry = S1_ROOT + ((VA >> 30) & 0x1ff) * 8;
        let table = machine.word(entry) & 0x0000_ffff_ffff_f000;
        let l3 = S2_L3 + ((table >> 12) & 0x1ff) * 8;
        machine.put(l3, 0);
        assert_eq!(machine.run(), Some((0x400, 2)), "jit {jit}");
        let regs = machine.regs();
        assert_eq!(
            regs[reg::ESR_EL2] & 0xfc00_01ff,
            0x9000_0000 | 1 << 7 | 0x07
        );
        assert_eq!(regs[reg::FAR_EL2], VA);
        assert_eq!(regs[reg::HPFAR_EL2] >> 4, table >> 12);
        // A write that stage 1 does not allow, to an IPA that stage 2 does
        // not map: the permission fault of stage 1 comes first, to EL1.
        let mut words = asm::load(0, VA).to_vec();
        words.push(str_(1, 0));
        let mut machine = Machine::new(GUEST, &words, jit);
        stage_1(&mut machine, VA, HOLE, 1 << 7);
        assert_eq!(machine.run(), Some((0x200, 1)), "jit {jit}");
        assert_eq!(machine.regs()[reg::ESR_EL1] & 0xfc00_007f, 0x9400_004f);
        // A read that stage 1 allows, of that IPA: stage 2's fault, to EL2.
        let mut words = asm::load(0, VA).to_vec();
        words.push(ldr(1, 0));
        let mut machine = Machine::new(GUEST, &words, jit);
        stage_1(&mut machine, VA, HOLE, 1 << 7);
        assert_eq!(machine.run(), Some((0x400, 2)), "jit {jit}");
        assert_eq!(machine.regs()[reg::HPFAR_EL2], hpfar(HOLE));
    }
}

#[test]
fn the_traps_of_hcr_el2_take_the_instructions_of_a_guest_to_el2() {
    let sctlr = encoding("SCTLR_EL1");
    let mmfr0 = encoding("ID_AA64MMFR0_EL1");
    let actlr = encoding("ACTLR_EL1");
    for jit in [false, true] {
        for (bit, word, class, el1_class) in [
            (sysreg::HCR_TWI, 0xd503_207f, 0x01u64, None),
            (sysreg::HCR_TWE, 0xd503_205f, 0x01, None),
            (sysreg::HCR_TVM, asm::msr(sctlr, 31), 0x18, None),
            (sysreg::HCR_TRVM, asm::mrs(1, sctlr), 0x18, None),
            (sysreg::HCR_TID3, asm::mrs(1, mmfr0), 0x18, None),
            (sysreg::HCR_TACR, asm::mrs(1, actlr), 0x18, None),
            (sysreg::HCR_TTLB, asm::sys(0x0438, 31), 0x18, None), // tlbi vmalle1
            (sysreg::HCR_TDZ, asm::sys(op_dc_zva(), 0), 0x18, None),
            (sysreg::HCR_TSW, asm::sys(0x03b2, 0), 0x18, None), // dc isw
            (sysreg::HCR_TPU, asm::sys(0x03a8, 31), 0x18, None), // ic iallu
            // HVC goes to EL2 with or without a bit; HCD makes it undefined,
            // which EL1 takes.
            (0, 0xd400_0002, 0x16, None),
            (sysreg::HCR_HCD, 0xd400_0002, 0, Some(0x00)),
        ] {
            let mut words = asm::load(0, DATA).to_vec();
            words.push(word);
            let at = CODE + 4 * (words.len() as u64 - 1);
            let mut machine = Machine::new(GUEST | bit, &words, jit);
            let ended = machine.run();
            if let Some(el1) = el1_class {
                assert_eq!(ended, Some((0x200, 1)), "{bit:#x} {word:#x} jit {jit}");
                assert_eq!(machine.regs()[reg::ESR_EL1] >> 26, el1);
                continue;
            }
            assert_eq!(ended, Some((0x400, 2)), "{bit:#x} {word:#x} jit {jit}");
            assert_eq!(machine.regs()[reg::ESR_EL2] >> 26, class, "{word:#x}");
            let expected = if class == 0x16 { at + 4 } else { at };
            assert_eq!(machine.regs()[reg::ELR_EL2], expected, "{word:#x}");
            // Without the bit the instruction runs, or calls the machine.
            if bit != 0 && class != 0x01 {
                let mut machine = Machine::new(GUEST, &words, jit);
                assert_eq!(machine.run(), None, "{bit:#x} {word:#x} jit {jit}");
            }
        }
        // TSC: SMC traps to EL2 with its immediate, at itself.
        let mut machine = Machine::new(GUEST | sysreg::HCR_TSC, &[0xd400_0063], jit);
        assert_eq!(machine.run(), Some((0x400, 2)));
        assert_eq!(machine.regs()[reg::ESR_EL2], 0x5e00_0003);
        assert_eq!(machine.regs()[reg::ELR_EL2], CODE);
        // TID2: CTR_EL0 at EL0 traps to EL2, where SCTLR_EL1.UCT lets EL0
        // read it; without UCT EL1 takes it first.
        let ctr = asm::mrs(1, encoding("CTR_EL0"));
        for (uct, ended) in [(true, Some((0x400, 2))), (false, Some((0x400, 1)))] {
            let mut machine = Machine::new(GUEST | sysreg::HCR_TID2, &[ctr], jit);
            if uct {
                machine.cpu.state.system.regs[reg::SCTLR_EL1] |= sysreg::sctlr::UCT;
            }
            assert!(machine.cpu.state.set_cpsr(0x3c0));
            machine.cpu.replace_state(machine.cpu.state.clone());
            assert_eq!(machine.run(), ended, "uct {uct} jit {jit}");
        }
    }
}

fn op_dc_zva() -> u16 {
    vmlab_hv_tcg_aarch64::oracle::asm::op::DC_ZVA
}

#[test]
fn the_traps_of_mdcr_cptr_and_cnthctl_take_their_registers_to_el2() {
    for jit in [false, true] {
        let mdscr = asm::mrs(1, encoding("MDSCR_EL1"));
        let cpacr = asm::mrs(1, encoding("CPACR_EL1"));
        let cntpct = asm::mrs(1, encoding("CNTPCT_EL0"));
        let cntp_ctl = asm::mrs(1, encoding("CNTP_CTL_EL0"));
        let cntvct = asm::mrs(1, encoding("CNTVCT_EL0"));
        for (row, value, word, trapped) in [
            (reg::MDCR_EL2, 1 << 9, mdscr, true),
            (reg::MDCR_EL2, 0, mdscr, false),
            (reg::CPTR_EL2, 1 << 31 | 3 << 20, cpacr, true),
            (reg::CNTHCTL_EL2, 1 << 11, cntpct, true),
            (reg::CNTHCTL_EL2, 1 << 10, cntp_ctl, true),
            (reg::CNTHCTL_EL2, 0, cntvct, false),
        ] {
            let mut machine = Machine::new(GUEST, &[word], jit);
            machine.cpu.state.system.regs[row] = value;
            machine.cpu.replace_state(machine.cpu.state.clone());
            let expected = trapped.then_some((0x400, 2));
            assert_eq!(machine.run(), expected, "{row} {value:#x} jit {jit}");
        }
    }
}

#[test]
fn a_guest_reads_vpidr_vmpidr_and_its_virtual_counter_behind_cntvoff() {
    for jit in [false, true] {
        let words = [
            asm::mrs(1, encoding("MIDR_EL1")),
            asm::mrs(2, encoding("MPIDR_EL1")),
            asm::mrs(3, encoding("CNTVCT_EL0")),
            asm::mrs(4, encoding("CNTPCT_EL0")),
        ];
        let mut machine = Machine::new(GUEST, &words, jit);
        let regs = &mut machine.cpu.state.system.regs;
        regs[reg::VPIDR_EL2] = 0x611f_0221;
        regs[reg::VMPIDR_EL2] = 0x8000_0003;
        regs[sysreg::index("CNTVOFF_EL2")] = 400;
        machine.cpu.replace_state(machine.cpu.state.clone());
        assert_eq!(machine.run(), None, "jit {jit}");
        let state = &machine.cpu.state;
        assert_eq!(
            (state.x(1), state.x(2), state.x(3), state.x(4)),
            (0x611f_0221, 0x8000_0003, 600, 1000),
            "jit {jit}"
        );
    }
    // At EL2 the names give the CPU's own identity and the counter has no
    // offset (E2H is set).
    let words = [
        asm::mrs(1, encoding("MIDR_EL1")),
        asm::mrs(3, encoding("CNTVCT_EL0")),
    ];
    let mut machine = Machine::new(GUEST, &words, false);
    let regs = &mut machine.cpu.state.system.regs;
    regs[reg::VPIDR_EL2] = 0x611f_0221;
    regs[sysreg::index("CNTVOFF_EL2")] = 400;
    let midr = regs[reg::MIDR_EL1];
    assert!(machine.cpu.state.set_cpsr(0x3c9));
    machine.cpu.replace_state(machine.cpu.state.clone());
    assert_eq!(machine.run(), None);
    assert_eq!(
        (machine.cpu.state.x(1), machine.cpu.state.x(3)),
        (midr, 1000)
    );
}

#[test]
fn a_virtual_interrupt_is_taken_at_el1_where_pstate_lets_it() {
    let isr = asm::mrs(1, encoding("ISR_EL1"));
    for (hcr, daif, taken) in [
        // VI with IMO: an IRQ that EL1 takes, from EL1 with SP_EL1.
        (sysreg::HCR_IMO | sysreg::HCR_VI, 0x0, Some((0x280, 1))),
        (sysreg::HCR_IMO | sysreg::HCR_VI, 0xf, None),
        // VF with FMO: an FIQ.
        (sysreg::HCR_FMO | sysreg::HCR_VF, 0x0, Some((0x300, 1))),
        // VI without IMO: nothing.
        (sysreg::HCR_VI, 0x0, None),
    ] {
        let mut machine = Machine::new(GUEST | hcr, &[isr], false);
        assert!(machine.cpu.state.set_cpsr(0x005 | daif << 6));
        machine.cpu.replace_state(machine.cpu.state.clone());
        assert_eq!(machine.run(), taken, "{hcr:#x} {daif:#x}");
        if taken.is_none() && hcr & sysreg::HCR_IMO != 0 {
            // ISR_EL1 shows the virtual IRQ.
            assert_eq!(machine.cpu.state.x(1), 1 << 7);
        }
    }
}

#[test]
fn a_new_vmid_and_a_tlbi_by_ipa_drop_the_entries_of_the_guest() {
    let mut state = State::reset_at_el2(CODE, &V8_5_EL2);
    let regs = &mut state.system.regs;
    regs[reg::HCR_EL2] = GUEST;
    regs[reg::VTCR_EL2] = VTCR;
    regs[reg::VTTBR_EL2] = S2_ROOT;
    assert!(state.set_cpsr(0x3c5));
    let mut memory = FlatMemory::new(RAM, vec![0; 0x10_0000]);
    let mut put = |at: u64, value: u64| memory.write(at, &value.to_le_bytes()).unwrap();
    put(S2_ROOT + 8, S2_L2 | 3);
    put(S2_L2, S2_L3 | 3);
    put(
        S2_L3 + ((ALIAS >> 12) & 0x1ff) * 8,
        s2_page(OTHER, true, true),
    );
    let mut mmu = mmu::Mmu::new(&state);
    assert_eq!(mmu.regime(), Regime::El10);
    let (pa, _) = mmu
        .translate(&mut memory, ALIAS, Kind::Read, false)
        .unwrap();
    assert_eq!(pa, OTHER);
    assert_eq!(mmu.entries(), 1);
    // To EL2 and back with another VMID: the entry of the old one goes.
    state.system.regs[reg::VTTBR_EL2] = S2_ROOT | 1 << 48;
    assert!(state.set_cpsr(0x3c9));
    mmu.sync(&state);
    assert!(state.set_cpsr(0x3c5));
    mmu.sync(&state);
    assert_eq!(mmu.hit(ALIAS, 8, mmu::flag::PR), None);
    mmu.translate(&mut memory, ALIAS, Kind::Read, false)
        .unwrap();
    assert!(mmu.hit(ALIAS, 8, mmu::flag::PR).is_some());
    // A TLBI by IPA drops every entry of EL1&0.
    mmu.flush_regime(Regime::El10);
    assert_eq!(mmu.hit(ALIAS, 8, mmu::flag::PR), None);
}

#[test]
fn the_address_translation_instructions_give_the_ipa_or_the_pa_or_the_stage_that_faults() {
    for jit in [false, true] {
        let words = [
            asm::sys(0x03c0, 1), // at s1e1r, x1
            asm::mrs(2, encoding("PAR_EL1")),
            asm::sys(0x23c4, 1), // at s12e1r, x1
            asm::mrs(3, encoding("PAR_EL1")),
            asm::sys(0x23c4, 4), // at s12e1r, x4
            asm::mrs(5, encoding("PAR_EL1")),
        ];
        let mut machine = Machine::new(GUEST, &words, jit);
        assert!(machine.cpu.state.set_cpsr(0x3c9));
        machine.cpu.state.set_x(1, ALIAS + 0x10);
        machine.cpu.state.set_x(4, HOLE);
        machine.cpu.replace_state(machine.cpu.state.clone());
        assert_eq!(machine.run(), None, "jit {jit}");
        let state = &machine.cpu.state;
        // Stage 1 of EL1 is off: AT S1E1R gives the IPA, S12E1R the PA.
        assert_eq!(state.x(2) & 0x0000_ffff_ffff_f001, ALIAS);
        assert_eq!(state.x(3) & 0x0000_ffff_ffff_f001, OTHER);
        // A translation fault of stage 2, level 3: F, FST, S.
        assert_eq!(state.x(5) & 0x3ff, 1 | 0x07 << 1 | 1 << 9);
    }
}

#[test]
fn the_registers_of_a_gicv3_virtual_cpu_interface_are_those_of_apple_m1_only() {
    let vtr = sysreg::index("ICH_VTR_EL2");
    let lr0 = sysreg::index("ICH_LR0_EL2");
    let mut state = State::reset_at_el2(0, &sysreg::APPLE_M1_FIRESTORM);
    assert_eq!(sysreg::check(vtr, false, &state), Ok(()));
    assert_eq!(state.system.regs[vtr] & 0xf, 3);
    // ELRSR: a bit for each list register with no state.
    let env = sysreg::Environment::default();
    let elrsr = sysreg::index("ICH_ELRSR_EL2");
    assert_eq!(sysreg::read(elrsr, &state, &env), 0xf);
    state.system.regs[lr0 + 1] = 1 << 62;
    assert_eq!(sysreg::read(elrsr, &state, &env), 0xd);
    let el2 = State::reset_at_el2(0, &V8_5_EL2);
    assert_eq!(
        sysreg::check(vtr, false, &el2),
        Err(sysreg::Denied::Undefined)
    );
}
