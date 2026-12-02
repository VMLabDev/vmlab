//! Windows of a boot (card C13b, #1144): the form of the boot lockstep of
//! DESIGN.md O4 that ends in under two hours for a whole Debian boot.
//!
//! A boot of our machine to agent ready writes the state of its CPU and its
//! RAM at points of the boot (`VMLAB_HV_A64_WINDOWS`, in `vmlab-hv-vmm`).
//! Each point is a window: QEMU starts from that state, and our CPU follows
//! its stream before every instruction, as in O4, until the window ends. The
//! leader starts at EL2 (`virtualization=on`) and runs a prelude from its
//! flash that writes every register of EL1 and EL0 and leaves with `ERET`,
//! so the first instruction that the leader runs at EL1 or EL0 is the first
//! instruction of the window.
//!
//! A window ends at its budget, at the first access outside RAM (a device:
//! the leader has none of ours, and our follower has only RAM), at `WFI`, at
//! `HVC` or `SMC`, at an interrupt (the leader has a GIC that nobody turned
//! on, so none comes), and at the first CPU difference.
//!
//! What a window does not prove: the moment and the handling of an
//! interrupt, every device and its DMA, and the code that runs only around
//! a device access. Those stay with the O4 run from the reset and with S1.
//! It proves the CPU on the instructions of the kernel and of user space
//! where the boot spends its time, in every phase of it.
//!
//! The Raspberry Pi machines (phase raspi RO2, card #1526) have their RAM
//! at 0, where `virt` has its flash, and no flash. Their windows run with
//! the leader on QEMU's `raspi3b` or `raspi4b` ([`Layout`]): the prelude is
//! loaded into the top MiB of the VideoCore's memory (`RASPI_PRELUDE`),
//! which the ARM never runs and our framebuffer does not reach, every CPU
//! resets into it there (`rvbar`), the secondary CPUs park in `WFI` before
//! CPU 0 leaves it (`park`), and our RAM is loaded around it. The follower's RAM holds the same prelude at
//! the same place, so both sides read the same bytes everywhere.
//!
//! QEMU is a black box here (S6). Nothing in this module is part of a
//! product path.

use super::{Compared, Core, Vectors, apply_system, asm, compared, system_of};
use crate::state::State;
use crate::sysreg;

/// The first line of a window file.
const MAGIC: &str = "vmlab-a64-window 1";

/// Where the data of the prelude starts in its flash image.
pub const DATA: u64 = 0x1_0000;
/// The first bytes of RAM, where QEMU puts the device tree of a machine that
/// starts from its flash. The leader gets the RAM above them as a file, and
/// the prelude copies these from its flash image, at `LOW_IN_FLASH`.
pub const LOW: u64 = 0x10_0000;
const LOW_IN_FLASH: u64 = 0x10_0000;
/// Where the RAM of `virt` starts.
pub const VIRT_RAM_BASE: u64 = 0x4000_0000;
/// Where the prelude of a Raspberry Pi window is, in the leader's RAM and
/// in the follower's: the last MiB below 0x3f00_0000, inside the
/// VideoCore's memory of both boards (0x3c00_0000 to 0x4000_0000, `gpu_mem`
/// of 64 MiB, whose framebuffer starts at its bottom), and below the
/// peripherals of the Pi 3B.
pub const RASPI_PRELUDE: u64 = 0x3ef0_0000;
/// The RAM that the prelude of a Raspberry Pi window takes.
pub const RASPI_SPAN: u64 = 0x10_0000;

/// The machine that a window runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// `virt`: RAM at 0x4000_0000, the prelude in the flash at 0.
    Virt,
    /// QEMU's `raspi3b` (group B1): RAM at 0, a Cortex-A53.
    Raspi3b,
    /// QEMU's `raspi4b` (group B2): RAM at 0, a Cortex-A72.
    Raspi4b,
}

impl Layout {
    /// `virt`, `raspi3b` or `raspi4b`.
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "virt" => Some(Self::Virt),
            "raspi3b" => Some(Self::Raspi3b),
            "raspi4b" => Some(Self::Raspi4b),
            _ => None,
        }
    }

    /// The name of QEMU's machine.
    pub fn name(self) -> &'static str {
        match self {
            Self::Virt => "virt",
            Self::Raspi3b => "raspi3b",
            Self::Raspi4b => "raspi4b",
        }
    }

    /// Where RAM starts.
    pub fn ram_base(self) -> u64 {
        match self {
            Self::Virt => VIRT_RAM_BASE,
            Self::Raspi3b | Self::Raspi4b => 0,
        }
    }

    /// Where the leader runs the prelude: the flash of `virt`, or RAM.
    pub fn prelude_at(self) -> u64 {
        match self {
            Self::Virt => 0,
            Self::Raspi3b | Self::Raspi4b => RASPI_PRELUDE,
        }
    }

    /// The CPU of the board's QEMU machine, which the board fixes; `None`
    /// for `virt`, whose CPU is the leader's choice.
    pub fn board_cpu(self) -> Option<&'static str> {
        match self {
            Self::Virt => None,
            Self::Raspi3b => Some("cortex-a53"),
            Self::Raspi4b => Some("cortex-a72"),
        }
    }

    /// The RAM of the leader, from the RAM of our machine (`len` bytes from
    /// `ram_base`): the ranges of offsets into it that the leader loads as
    /// files, each with the address it goes to. On `virt` the prelude
    /// copies the first `LOW` bytes, where QEMU puts its device tree; on a
    /// Raspberry Pi the prelude's span is left out.
    pub fn loads(self, len: u64) -> Vec<(std::ops::Range<u64>, u64)> {
        let base = self.ram_base();
        let parts = match self {
            Self::Virt => [LOW..len, len..len],
            Self::Raspi3b | Self::Raspi4b => {
                let at = RASPI_PRELUDE - base;
                [0..at.min(len), (at + RASPI_SPAN).min(len)..len]
            }
        };
        parts
            .into_iter()
            .filter(|part| !part.is_empty())
            .map(|part| {
                let address = base + part.start;
                (part, address)
            })
            .collect()
    }

    /// Put the prelude `image` into the follower's RAM where the leader has
    /// it (a Raspberry Pi), the rest of its span zero as in the leader. On
    /// `virt` the prelude is in the flash, outside RAM, and RAM keeps ours.
    pub fn overlay(self, ram: &mut [u8], image: &[u8]) {
        if self == Self::Virt {
            return;
        }
        let at = (RASPI_PRELUDE - self.ram_base()) as usize;
        let end = (at + RASPI_SPAN as usize).min(ram.len());
        if at >= end {
            return;
        }
        ram[at..end].fill(0);
        let len = image.len().min(end - at);
        ram[at..at + len].copy_from_slice(&image[..len]);
    }
}
const AT_X: u32 = 0;
const AT_SP: u32 = 248;
const AT_PC: u32 = 256;
const AT_CPSR: u32 = 264;
const AT_COUNTER: u32 = 272;
const AT_FPCR: u32 = 280;
const AT_FPSR: u32 = 288;
/// A word for each CPU of a Raspberry Pi window, that the CPU sets when it
/// has parked: CPU 0 waits for the other three, so that no instruction of
/// theirs runs after the window starts.
const AT_PARKED: u32 = 448;
const AT_V: u32 = 512;
const AT_SYSTEM: u32 = 1024;

/// The encodings of the registers of EL2 and the others that the prelude
/// writes and that no table of ours has: op0, op1, CRn, CRm and op2 as the
/// 16 bits of `MRS` and `MSR`.
mod reg {
    pub const HCR_EL2: u16 = 0xe088;
    pub const CPTR_EL2: u16 = 0xe08a;
    pub const CNTHCTL_EL2: u16 = 0xe708;
    pub const CNTVOFF_EL2: u16 = 0xe703;
    pub const VPIDR_EL2: u16 = 0xe000;
    pub const VMPIDR_EL2: u16 = 0xe005;
    pub const SPSR_EL2: u16 = 0xe200;
    pub const ELR_EL2: u16 = 0xe201;
    pub const SP_EL1: u16 = 0xe208;
    pub const SP_EL0: u16 = 0xc208;
    pub const MIDR_EL1: u16 = 0xc000;
    pub const MPIDR_EL1: u16 = 0xc005;
    pub const CNTPCT_EL0: u16 = 0xdf01;
    pub const FPCR: u16 = 0xda20;
    pub const FPSR: u16 = 0xda21;
    pub const OSLAR_EL1: u16 = 0x8084;
    pub const DBGCLAIMSET_EL1: u16 = 0x83c6;
}

/// The state of our CPU at the start of a window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Start {
    /// The instructions that the CPU had run.
    pub instructions: u64,
    /// Where the RAM of the window file starts: 0x4000_0000 on `virt`, 0 on
    /// a Raspberry Pi. A file without the line is of `virt`.
    pub ram_base: u64,
    /// The virtual count of the generic timer.
    pub counter: u64,
    pub core: Core,
    pub vectors: Vectors,
    /// The registers of `compared()`, by the names of the plugin API.
    pub system: Vec<(String, u64)>,
}

impl Start {
    pub fn of(state: &State, instructions: u64, counter: u64) -> Self {
        let list = compared();
        let values = system_of(state, &list);
        Self {
            instructions,
            ram_base: VIRT_RAM_BASE,
            counter,
            core: Core::of(state),
            vectors: Vectors::of(state),
            system: list
                .iter()
                .zip(values)
                .map(|(register, value)| (register.qemu.to_string(), value))
                .collect(),
        }
    }

    /// The text of a window file.
    pub fn to_text(&self) -> String {
        let mut text = format!(
            "{MAGIC}\ninstructions {}\nram {:x}\ncounter {:x}\ncore",
            self.instructions, self.ram_base, self.counter
        );
        for value in self.core.x {
            text.push_str(&format!(" {value:x}"));
        }
        text.push_str(&format!(
            " {:x} {:x} {:x}\nfp {:x} {:x}\nv",
            self.core.sp, self.core.pc, self.core.cpsr, self.vectors.fpcr, self.vectors.fpsr
        ));
        for value in self.vectors.v {
            text.push_str(&format!(" {value:x}"));
        }
        text.push('\n');
        for (name, value) in &self.system {
            text.push_str(&format!("sys {name} {value:x}\n"));
        }
        text
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let mut lines = text.lines();
        if lines.next() != Some(MAGIC) {
            return Err("not a window file".into());
        }
        let hex = |word: &str| u128::from_str_radix(word, 16).map_err(|e| format!("{word}: {e}"));
        let mut start = Self {
            instructions: 0,
            ram_base: VIRT_RAM_BASE,
            counter: 0,
            core: Core {
                x: [0; 31],
                sp: 0,
                pc: 0,
                cpsr: 0,
            },
            vectors: Vectors::default(),
            system: Vec::new(),
        };
        for line in lines {
            let mut words = line.split(' ');
            match words.next() {
                Some("instructions") => {
                    start.instructions = words
                        .next()
                        .ok_or("no count")?
                        .parse()
                        .map_err(|e| format!("{e}"))?;
                }
                Some("ram") => start.ram_base = hex(words.next().ok_or("no RAM base")?)? as u64,
                Some("counter") => start.counter = hex(words.next().ok_or("no counter")?)? as u64,
                Some("core") => {
                    let values = words.map(hex).collect::<Result<Vec<_>, _>>()?;
                    if values.len() != 34 {
                        return Err("the core line has not 34 values".into());
                    }
                    for (n, value) in values[..31].iter().enumerate() {
                        start.core.x[n] = *value as u64;
                    }
                    start.core.sp = values[31] as u64;
                    start.core.pc = values[32] as u64;
                    start.core.cpsr = values[33] as u32;
                }
                Some("fp") => {
                    let values = words.map(hex).collect::<Result<Vec<_>, _>>()?;
                    if values.len() != 2 {
                        return Err("the fp line has not 2 values".into());
                    }
                    start.vectors.fpcr = values[0] as u32;
                    start.vectors.fpsr = values[1] as u32;
                }
                Some("v") => {
                    let values = words.map(hex).collect::<Result<Vec<_>, _>>()?;
                    if values.len() != 32 {
                        return Err("the v line has not 32 values".into());
                    }
                    start.vectors.v.copy_from_slice(&values);
                }
                Some("sys") => {
                    let name = words.next().ok_or("no name")?;
                    let value = hex(words.next().ok_or("no value")?)? as u64;
                    start.system.push((name.to_string(), value));
                }
                Some("") | None => {}
                Some(other) => return Err(format!("unknown line {other}")),
            }
        }
        Ok(start)
    }

    /// The values of `list`, from the registers of the file. `None`: the
    /// file has no value for one of them.
    pub fn values(&self, list: &[Compared]) -> Option<Vec<u64>> {
        list.iter()
            .map(|register| {
                self.system
                    .iter()
                    .find(|(name, _)| name == register.qemu)
                    .map(|(_, value)| *value)
            })
            .collect()
    }

    /// Our CPU at the start of the window, as the CPU of the lockstep
    /// (`QEMU_CORTEX_A53`, whose ID registers are those of the leader).
    /// `None`: the file misses a register, or its CPSR names no state.
    pub fn state(&self) -> Option<State> {
        self.state_as(&sysreg::QEMU_CORTEX_A53)
    }

    /// Our CPU at the start of the window as `model`: `vmlab-v8.5` against
    /// the leader `max` (phase-aarch64-v8x K6, card Y7).
    pub fn state_as(&self, model: &'static sysreg::CpuModel) -> Option<State> {
        let mut state = State::reset_as(self.core.pc, model);
        let list = compared();
        let values = self.values(&list)?;
        apply_system(&mut state, &list, &values);
        if !self.core.apply(&mut state) {
            return None;
        }
        self.vectors.apply(&mut state);
        Some(state)
    }

    /// The exception level of the window.
    pub fn el(&self) -> u32 {
        self.core.cpsr >> 2 & 3
    }
}

/// `LDR Xt, [Xn, #offset]`, the offset a multiple of 8 below 32768.
fn ldr(rt: u32, rn: u32, offset: u32) -> u32 {
    debug_assert!(offset.is_multiple_of(8) && offset < 32768);
    0xf940_0000 | (offset / 8) << 10 | (rn & 31) << 5 | (rt & 31)
}

/// `LDR Qt, [Xn, #offset]`, the offset a multiple of 16.
fn ldr_q(rt: u32, rn: u32, offset: u32) -> u32 {
    debug_assert!(offset.is_multiple_of(16) && offset < 65536);
    0x3dc0_0000 | (offset / 16) << 10 | (rn & 31) << 5 | (rt & 31)
}

/// `LDR Xt, [Xn], #8`.
fn ldr_next(rt: u32, rn: u32) -> u32 {
    0xf840_0400 | 8 << 12 | (rn & 31) << 5 | (rt & 31)
}

/// `STR Xt, [Xn], #8`.
fn str_next(rt: u32, rn: u32) -> u32 {
    0xf800_0400 | 8 << 12 | (rn & 31) << 5 | (rt & 31)
}

/// `SUBS Xd, Xn, #1`.
fn subs_one(rd: u32, rn: u32) -> u32 {
    0xf100_0400 | (rn & 31) << 5 | (rd & 31)
}

/// `B.NE` to an offset in instructions.
fn b_ne(offset: i32) -> u32 {
    0x5400_0001 | (offset as u32 & 0x7_ffff) << 5
}

/// `SUB Xd, Xn, Xm`.
fn sub(rd: u32, rn: u32, rm: u32) -> u32 {
    0xcb00_0000 | (rm & 31) << 16 | (rn & 31) << 5 | (rd & 31)
}

/// Where the prelude writes one register of `compared()`, and what it
/// writes there: the register itself, or the one that sets it.
fn target(register: &Compared, value: u64) -> Option<(u16, u64)> {
    match (register.qemu, register.row) {
        ("SP_EL1", None) => Some((reg::SP_EL1, value)),
        // OSLSR_EL1 has the lock in bit 1, and OSLAR_EL1 sets it from bit 0.
        ("OSLSR_EL1", _) => Some((reg::OSLAR_EL1, value >> 1 & 1)),
        // A read of DBGCLAIMCLR_EL1 gives the claim tags that are set.
        ("DBGCLAIMCLR_EL1", _) => Some((reg::DBGCLAIMSET_EL1, value)),
        // The status bit of a timer control is a function of the time.
        ("CNTV_CTL_EL0" | "CNTP_CTL_EL0", Some(row)) => {
            Some((sysreg::ROWS[row].encoding, value & 3))
        }
        (_, Some(row)) => Some((sysreg::ROWS[row].encoding, value)),
        (_, None) => None,
    }
}

/// `AND X0, X0, #0xff`: Aff0 of an MPIDR.
const AND_X0_FF: u32 = 0x9240_1c00;
/// `WFI`.
const WFI: u32 = 0xd503_207f;
/// `WFE`.
const WFE: u32 = 0xd503_205f;
/// `SEV`: the CPU in `WFE` wakes.
const SEV: u32 = 0xd503_209f;

/// `STR Xt, [Xn, Xm, LSL #3]`.
fn str_indexed(rt: u32, rn: u32, rm: u32) -> u32 {
    0xf820_7800 | (rm & 31) << 16 | (rn & 31) << 5 | (rt & 31)
}

/// `STR Xt, [Xn, #offset]`, the offset a multiple of 8.
fn str_at(rt: u32, rn: u32, offset: u32) -> u32 {
    debug_assert!(offset.is_multiple_of(8) && offset < 32768);
    0xf900_0000 | (offset / 8) << 10 | (rn & 31) << 5 | (rt & 31)
}

/// `CBNZ Xt` to an offset in instructions.
fn cbnz(rt: u32, offset: i32) -> u32 {
    0xb500_0000 | (offset as u32 & 0x7_ffff) << 5 | (rt & 31)
}

/// The start of a Raspberry Pi prelude, linked at `at`. Every CPU resets
/// into it. A CPU other than 0 sets its word at `AT_PARKED`, sends an
/// event, and waits in `WFI` for good: nothing wakes it, as no interrupt is
/// routed to it. CPU 0 waits in `WFE` until the three have set theirs, and
/// puts the words back to 0, as the follower's copy of the prelude has
/// them. QEMU's plugin carried the records of another CPU in
/// CPU 0's stream (`a64_boot_lockstep`, card RC1, and the first runs of
/// card #1526, where QEMU first ran a parked CPU about 20,000 instructions
/// into a window); with this they all fall inside the prelude, which the
/// follower skips.
fn park(at: u64) -> Vec<u32> {
    let parked = at + DATA + u64::from(AT_PARKED);
    let mut words = vec![asm::mrs(0, reg::MPIDR_EL1), AND_X0_FF, cbz(0, 10)];
    // CPU 1, 2 or 3: nine instructions.
    words.extend(asm::load(1, parked));
    words.extend([
        asm::movz(2, 1, 0),
        str_indexed(2, 1, 0),
        SEV,
        WFI,
        asm::b(-1),
    ]);
    // CPU 0: wait for the words of the three, then clear them.
    words.extend(asm::load(1, parked));
    words.extend([
        ldr(2, 1, 8),
        ldr(3, 1, 16),
        ldr(4, 1, 24),
        asm::and(2, 2, 3),
        asm::and(2, 2, 4),
        cbnz(2, 3),
        WFE,
        asm::b(-7),
        str_at(31, 1, 8),
        str_at(31, 1, 16),
        str_at(31, 1, 24),
    ]);
    words
}

/// `CBZ Xt` to an offset in instructions.
fn cbz(rt: u32, offset: i32) -> u32 {
    0xb400_0000 | (offset as u32 & 0x7_ffff) << 5 | (rt & 31)
}

/// The image of the prelude of the leader on `layout`. On `virt` it is the
/// flash: the prelude at 0, its data at `DATA`, and `low`, the first `LOW`
/// bytes of our RAM, at `LOW_IN_FLASH`. On a Raspberry Pi it is the prelude
/// and its data alone, to be loaded at `RASPI_PRELUDE`, where every CPU
/// starts and all but CPU 0 wait in `WFI`; `low` is not used. `None`: the
/// file misses a register of `compared()`.
pub fn prelude(start: &Start, layout: Layout, low: &[u8]) -> Option<Vec<u8>> {
    let list = compared();
    let values = start.values(&list)?;
    let at = layout.prelude_at();
    let mut words = Vec::new();
    if layout == Layout::Virt {
        // The first bytes of RAM, eight at a time.
        words.extend(asm::load(2, LOW_IN_FLASH));
        words.extend(asm::load(3, VIRT_RAM_BASE));
        words.extend(asm::load(4, LOW / 8));
        words.extend([ldr_next(0, 2), str_next(0, 3), subs_one(4, 4), b_ne(-3)]);
    } else {
        // The secondary CPUs reset here too: they wait for good.
        words.extend(park(at));
    }
    // X1 points at the data.
    words.extend(asm::load(1, at + DATA));
    // EL1 in AArch64 with no trap to EL2, the FP registers open to EL2,
    // the physical counter and timer open to EL1, and the IDs of the CPU.
    for (register, value) in [
        (reg::HCR_EL2, 1u64 << 31),
        (reg::CPTR_EL2, 0x33ff),
        (reg::CNTHCTL_EL2, 3),
    ] {
        words.extend(asm::load(0, value));
        words.push(asm::msr(register, 0));
    }
    words.push(asm::mrs(0, reg::MIDR_EL1));
    words.push(asm::msr(reg::VPIDR_EL2, 0));
    words.push(asm::mrs(0, reg::MPIDR_EL1));
    words.push(asm::msr(reg::VMPIDR_EL2, 0));
    words.push(asm::ISB);
    // The virtual count starts at ours: CNTVOFF_EL2 is the physical count
    // now less it.
    words.push(ldr(2, 1, AT_COUNTER));
    words.push(asm::mrs(0, reg::CNTPCT_EL0));
    words.push(sub(0, 0, 2));
    words.push(asm::msr(reg::CNTVOFF_EL2, 0));
    let mut data = vec![0u8; AT_SYSTEM as usize + 8 * list.len()];
    let mut put = |at: u32, value: u64| {
        data[at as usize..at as usize + 8].copy_from_slice(&value.to_le_bytes());
    };
    for (n, value) in start.core.x.iter().enumerate() {
        put(AT_X + 8 * n as u32, *value);
    }
    put(AT_SP, start.core.sp);
    put(AT_PC, start.core.pc);
    put(AT_CPSR, u64::from(start.core.cpsr));
    put(AT_COUNTER, start.counter);
    put(AT_FPCR, u64::from(start.vectors.fpcr));
    put(AT_FPSR, u64::from(start.vectors.fpsr));
    for (n, register) in list.iter().enumerate() {
        let Some((encoding, value)) = target(register, values[n]) else {
            continue;
        };
        let at = AT_SYSTEM + 8 * n as u32;
        put(at, value);
        words.push(ldr(0, 1, at));
        words.push(asm::msr(encoding, 0));
    }
    // The stack pointer in use is the one of the core registers.
    let banked = if start.el() == 1 && start.core.cpsr & 1 != 0 {
        reg::SP_EL1
    } else {
        reg::SP_EL0
    };
    words.push(ldr(0, 1, AT_SP));
    words.push(asm::msr(banked, 0));
    words.push(ldr(0, 1, AT_CPSR));
    words.push(asm::msr(reg::SPSR_EL2, 0));
    words.push(ldr(0, 1, AT_PC));
    words.push(asm::msr(reg::ELR_EL2, 0));
    words.push(ldr(0, 1, AT_FPCR));
    words.push(asm::msr(reg::FPCR, 0));
    words.push(ldr(0, 1, AT_FPSR));
    words.push(asm::msr(reg::FPSR, 0));
    for n in 0..32 {
        words.push(ldr_q(n, 1, AT_V + 16 * n));
    }
    // SP_EL2 takes the data, and X0 to X30 come from it.
    words.push(asm::add(31, 1, 0));
    for n in (0..31).rev() {
        words.push(ldr(n, 31, AT_X + 8 * n));
    }
    words.push(asm::ISB);
    words.push(asm::ERET);
    let mut image = asm::bytes(&words);
    assert!(image.len() as u64 <= DATA, "the prelude outgrew its space");
    image.resize(DATA as usize, 0);
    for (n, value) in start.vectors.v.iter().enumerate() {
        let at = AT_V as usize + 16 * n;
        data[at..at + 16].copy_from_slice(&value.to_le_bytes());
    }
    image.extend(data);
    if layout != Layout::Virt {
        assert!(
            image.len() as u64 <= RASPI_SPAN,
            "the prelude outgrew its span"
        );
        return Some(image);
    }
    image.resize(LOW_IN_FLASH as usize, 0);
    let mut first = low.to_vec();
    first.resize(LOW as usize, 0);
    image.extend(first);
    Some(image)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generated::decode::{Record, decode};

    fn sample() -> State {
        let mut state = State::reset_as(0xffff_8000_1234_5678, &sysreg::QEMU_CORTEX_A53);
        for n in 0..31 {
            state.set_x(n, 0x1111_0000 + n as u64);
        }
        // EL1 with SP_EL1, IRQs open.
        assert!(state.set_cpsr(0x0000_0345 | 0x6000_0000));
        state.set_sp(0xffff_8000_0abc_d000);
        for n in 0..32 {
            state.set_v(n, (n as u128) << 64 | 0x77);
        }
        state.set_fpcr(0x0300_0000);
        state.set_fpsr(0x10);
        let list = compared();
        let mut values = system_of(&state, &list);
        for (register, value) in list.iter().zip(values.iter_mut()) {
            match register.qemu {
                "TTBR1_EL1" => *value = 0x4123_4000,
                "VBAR_EL1" => *value = 0xffff_8000_1000_0800,
                "SP_EL0" => *value = 0x0000_ffff_f000_0000,
                _ => {}
            }
        }
        apply_system(&mut state, &list, &values);
        state.set_sp(0xffff_8000_0abc_d000);
        state
    }

    #[test]
    fn a_window_file_gives_back_the_state_that_wrote_it() {
        let state = sample();
        let start = Start::of(&state, 12_345_678_901, 0xabcdef);
        let text = start.to_text();
        let parsed = Start::parse(&text).expect("the file parses");
        assert_eq!(parsed, start);
        let back = parsed.state().expect("the state builds");
        assert_eq!(Core::of(&back), Core::of(&state));
        assert_eq!(Vectors::of(&back), Vectors::of(&state));
        let list = compared();
        assert_eq!(system_of(&back, &list), system_of(&state, &list));
        assert_eq!(parsed.el(), 1);
        assert!(Start::parse("something else").is_err());
    }

    #[test]
    fn the_prelude_is_instructions_that_end_in_eret_and_data_that_holds_the_state() {
        let start = Start::of(&sample(), 1, 0x99);
        let image = prelude(&start, Layout::Virt, &[0x5a; 16]).expect("the prelude builds");
        let word = |at: usize| u32::from_le_bytes(image[at..at + 4].try_into().unwrap());
        let mut code = Vec::new();
        let mut at = 0;
        while word(at) != asm::ERET {
            code.push(word(at));
            at += 4;
        }
        assert!(at < DATA as usize);
        for word in &code {
            assert!(decode(*word).is_some(), "{word:08x} decodes");
        }
        let records: Vec<Record> = code
            .iter()
            .map(|word| decode(*word).unwrap().record)
            .collect();
        assert!(records.contains(&Record::MSR));
        assert!(records.contains(&Record::LDRQui));
        assert!(records.contains(&Record::LDRXui));
        assert_eq!(code.last(), Some(&asm::ISB));
        // The data: the core registers and the vectors at their places.
        let data = |offset: u32| {
            let at = DATA as usize + offset as usize;
            u64::from_le_bytes(image[at..at + 8].try_into().unwrap())
        };
        assert_eq!(data(AT_X + 8 * 7), 0x1111_0007);
        assert_eq!(data(AT_PC), 0xffff_8000_1234_5678);
        assert_eq!(data(AT_SP), 0xffff_8000_0abc_d000);
        assert_eq!(data(AT_CPSR), 0x6000_0345);
        assert_eq!(data(AT_COUNTER), 0x99);
        assert_eq!(data(AT_V + 16 * 3 + 8), 3);
        // The last loads fill X0 to X30 from the stack pointer of EL2, X0
        // last, and SP_EL1 takes the stack pointer of the core.
        assert_eq!(code[code.len() - 2], ldr(0, 31, AT_X));
        assert!(
            code.windows(2)
                .any(|pair| pair == [ldr(0, 1, AT_SP), asm::msr(reg::SP_EL1, 0)])
        );
        assert_eq!(sub(0, 0, 2), 0xcb02_0000);
        assert_eq!(ldr(2, 1, 272), 0xf940_8822);
        assert_eq!(ldr_q(5, 1, 512), 0x3dc0_8025);
        // The copy of the first bytes of RAM, and those bytes in the image.
        assert!(
            code.windows(4)
                .any(|four| four == [ldr_next(0, 2), str_next(0, 3), subs_one(4, 4), b_ne(-3)])
        );
        assert_eq!(ldr_next(0, 2), 0xf840_8440);
        assert_eq!(str_next(0, 3), 0xf800_8460);
        assert_eq!(subs_one(4, 4), 0xf100_0484);
        assert_eq!(b_ne(-3), 0x54ff_ffa1);
        assert_eq!(image.len() as u64, LOW_IN_FLASH + LOW);
        assert_eq!(image[LOW_IN_FLASH as usize + 15], 0x5a);
        assert_eq!(image[LOW_IN_FLASH as usize + 16], 0);
    }

    #[test]
    fn a_window_file_keeps_where_its_ram_starts_and_an_older_file_is_of_virt() {
        let start = Start {
            ram_base: 0,
            ..Start::of(&sample(), 7, 0x10)
        };
        let text = start.to_text();
        assert!(text.contains("\nram 0\n"));
        assert_eq!(Start::parse(&text).unwrap().ram_base, 0);
        let older: String = text
            .lines()
            .filter(|line| !line.starts_with("ram "))
            .map(|line| format!("{line}\n"))
            .collect();
        assert_eq!(Start::parse(&older).unwrap().ram_base, VIRT_RAM_BASE);
    }

    #[test]
    fn the_leader_of_a_raspberry_pi_loads_our_ram_from_0_around_the_prelude() {
        assert_eq!(Layout::named("raspi3b"), Some(Layout::Raspi3b));
        assert_eq!(Layout::named("raspi4b"), Some(Layout::Raspi4b));
        assert_eq!(Layout::named("virt"), Some(Layout::Virt));
        assert_eq!(Layout::named("raspi5"), None);
        assert_eq!(Layout::Raspi3b.ram_base(), 0);
        assert_eq!(Layout::Raspi4b.board_cpu(), Some("cortex-a72"));
        assert_eq!(Layout::Virt.board_cpu(), None);
        // The Pi 3B: RAM up to its peripherals at 0x3f00_0000, the
        // prelude's span its last MiB.
        assert_eq!(
            Layout::Raspi3b.loads(0x3f00_0000),
            vec![(0..RASPI_PRELUDE, 0)]
        );
        // The Pi 4B of QEMU's `raspi4b`, 2 GiB: RAM goes on above the span.
        assert_eq!(
            Layout::Raspi4b.loads(0x8000_0000),
            vec![
                (0..RASPI_PRELUDE, 0),
                (0x3f00_0000..0x8000_0000, 0x3f00_0000)
            ]
        );
        // `virt` as before: all but the first MiB, at 0x4010_0000.
        assert_eq!(
            Layout::Virt.loads(0x8000_0000),
            vec![(LOW..0x8000_0000, 0x4010_0000)]
        );
        // The follower holds the prelude where the leader has it, and zeros
        // in the rest of its span.
        let mut ram = vec![0x77u8; 0x3f00_0000];
        Layout::Raspi3b.overlay(&mut ram, &[1, 2, 3]);
        let at = RASPI_PRELUDE as usize;
        assert_eq!(&ram[at - 1..at + 4], &[0x77, 1, 2, 3, 0]);
        assert!(ram[at + 3..].iter().all(|byte| *byte == 0));
        let mut virt = vec![0x77u8; 64];
        Layout::Virt.overlay(&mut virt, &[1, 2, 3]);
        assert!(virt.iter().all(|byte| *byte == 0x77));
    }

    /// Run `cpu` until it leaves EL2, halts or takes an exception, at most
    /// `limit` instructions: why it stopped.
    fn run_prelude(cpu: &mut crate::Cpu<vmlab_hv_tcg::FlatMemory>, limit: u32) -> String {
        for _ in 0..limit {
            match cpu.step() {
                Ok(()) => {}
                Err(crate::Stop::Halt) => return "WFI".into(),
                Err(stop) => return format!("{stop:?}"),
            }
            if cpu.taken.is_some() {
                return format!("an exception at {:#x}", cpu.state.pc());
            }
            if cpu.state.context.el != 2 {
                return "EL1".into();
            }
        }
        "the limit".into()
    }

    #[test]
    fn a_raspberry_pi_prelude_runs_from_ram_at_0_parks_the_secondary_cpus_and_enters_the_window() {
        use crate::timer::Clock;
        use vmlab_hv_tcg::FlatMemory;
        let mut state = sample();
        // FP and SIMD open to EL1, as Linux has it: under VHE our EL2 reads
        // CPACR_EL1 as its own trap control, and the prelude loads Q0 to
        // Q31 after it writes it.
        state.system.regs[sysreg::reg::CPACR_EL1] = 3 << 20;
        state.refresh();
        let start = Start {
            ram_base: 0,
            ..Start::of(&state, 1, 0x99)
        };
        let image = prelude(&start, Layout::Raspi3b, &[]).expect("the prelude builds");
        assert!(image.len() as u64 <= RASPI_SPAN);
        let word = |at: usize| u32::from_le_bytes(image[at..at + 4].try_into().unwrap());
        // No copy of the first bytes: QEMU's `raspi3b` writes nothing there.
        let code: Vec<u32> = (0..DATA as usize / 4)
            .map(|n| word(4 * n))
            .take_while(|word| *word != asm::ERET)
            .collect();
        assert!(!code.contains(&ldr_next(0, 2)));
        assert!(
            code.windows(4)
                .any(|four| four == asm::load(1, RASPI_PRELUDE + DATA))
        );
        assert_eq!(AND_X0_FF, 0x9240_1c00);
        assert_eq!(cbz(0, 10), 0xb400_0140);
        assert_eq!(cbnz(2, 3), 0xb500_0062);
        assert_eq!(str_indexed(2, 1, 0), 0xf820_7822);
        assert_eq!(str_at(31, 1, 8), 0xf900_043f);
        let parking = park(RASPI_PRELUDE);
        assert_eq!(&code[..parking.len()], parking.as_slice());
        // The RAM of our Pi 3B from 0, with the prelude in it.
        let mut ram = vec![0u8; 0x3f00_0000];
        Layout::Raspi3b.overlay(&mut ram, &image);
        let model = &sysreg::V8_5_EL2;
        let cpu_at = |mpidr: u64, ram: Vec<u8>| {
            let mut state = State::reset_at_el2(RASPI_PRELUDE, model);
            state.system.regs[sysreg::reg::MPIDR_EL1] = mpidr;
            state.refresh();
            let mut cpu = crate::Cpu::new(FlatMemory::new(0, ram), state);
            cpu.clock = Clock::Manual(1000);
            cpu
        };
        let parked = RASPI_PRELUDE + DATA + u64::from(AT_PARKED);
        let word_at = |cpu: &mut crate::Cpu<FlatMemory>, address: u64| {
            use vmlab_hv_tcg::Memory;
            let mut bytes = [0u8; 8];
            cpu.memory.read(address, &mut bytes).unwrap();
            u64::from_le_bytes(bytes)
        };
        // A secondary CPU says that it parked, and waits in the WFI.
        let mut secondary = cpu_at(0x8000_0002, ram.clone());
        assert_eq!(run_prelude(&mut secondary, 16), "WFI");
        // It halted in the WFI, its PC at the branch back to it.
        assert_eq!(secondary.state.pc(), RASPI_PRELUDE + 4 * 11);
        assert_eq!(word_at(&mut secondary, parked + 16), 1);
        assert_eq!(word_at(&mut secondary, parked + 8), 0);
        // CPU 0 goes on once the three have parked.
        for cpu in 1..4 {
            let at = (parked + 8 * cpu) as usize;
            ram[at] = 1;
        }
        // CPU 0 reads its data from RAM and enters the window at EL1 with
        // its core and vector registers. Our CPU runs EL2 with VHE, so the
        // system registers of EL1 that the prelude writes land elsewhere
        // here: they are the leader's to check.
        let mut cpu = cpu_at(0x8000_0000, ram);
        assert_eq!(run_prelude(&mut cpu, 10_000), "EL1");
        assert_eq!(Core::of(&cpu.state), start.core);
        assert_eq!(Vectors::of(&cpu.state), start.vectors);
        // And leaves the words as the follower's copy has them.
        for cpu_number in 1..4 {
            assert_eq!(word_at(&mut cpu, parked + 8 * cpu_number), 0);
        }
    }

    #[test]
    fn the_registers_without_an_msr_of_their_own_are_written_through_the_ones_that_set_them() {
        let list = compared();
        let find = |name: &str| *list.iter().find(|r| r.qemu == name).unwrap();
        assert_eq!(target(&find("OSLSR_EL1"), 0xa), Some((reg::OSLAR_EL1, 1)));
        assert_eq!(target(&find("OSLSR_EL1"), 0x8), Some((reg::OSLAR_EL1, 0)));
        assert_eq!(
            target(&find("DBGCLAIMCLR_EL1"), 3),
            Some((reg::DBGCLAIMSET_EL1, 3))
        );
        assert_eq!(target(&find("SP_EL1"), 5), Some((reg::SP_EL1, 5)));
        assert_eq!(
            target(&find("CNTV_CTL_EL0"), 7).map(|(_, value)| value),
            Some(3)
        );
        assert_eq!(
            target(&find("TTBR0_EL1"), 9),
            Some((asm::reg::TTBR0_EL1, 9))
        );
    }
}
