//! The window boot lockstep of riscv64 against QEMU (DESIGN.md O3, card
//! C7), in the form of 3d:O4w.
//!
//! A boot of our machine writes the state of hart 0 and the RAM at points
//! of the boot (`VMLAB_HV_RV64_WINDOWS`, in `vmlab-hv-vmm`). Each point is a
//! window. QEMU starts with `-bios none` from a flash image that [`prelude`]
//! writes: M-mode code that puts back the bytes of RAM that QEMU writes
//! itself (its device tree), writes the FP registers, `fcsr` and every CSR
//! of M and S with the PMP entries, the integer registers last, and leaves
//! with `mret` into the mode and the PC of the window. Our hart starts from
//! the same state ([`Start::follower`]) on a flat copy of the RAM, and
//! follows QEMU's stream (the plugin `plugin/rv64lock.c`) before every
//! instruction, comparing the PC, the integer and FP registers, the
//! privilege and the CSRs of [`COMPARED`].
//!
//! Adopted from the leader: the value that a read of `time`, `cycle`,
//! `instret`, a hardware counter, `mip` or `sip` gives (the leader's clock
//! and devices are not ours), and of `misa`, whose B bit the Sail model
//! sets and QEMU does not (R3).
//!
//! A window ends at its budget, at the first access that RAM does not
//! answer (a device: the follower has only RAM), at `wfi`, at an interrupt
//! of the leader, or at the first CPU difference. An `ecall` does not end
//! it: OpenSBI is in the RAM image, so the window runs through M-mode until
//! OpenSBI touches a device.
//!
//! What it does not prove (3d:W1 to W5): the moment and the handling of an
//! interrupt, the devices and their DMA, and the code around a device
//! access. QEMU is a black box (X1). Nothing here is a product path.
//!
//! Sources read: L2 for the encodings of the prelude. No semantics.

use std::collections::BTreeMap;

use crate::exec::Cpu;
use crate::state::{Privilege, State};
use vmlab_hv_tcg::FlatMemory;

/// The first line of a window file.
const MAGIC: &str = "vmlab-rv64-window 1";

/// Where the flash of the leader starts: the reset ROM jumps there.
pub const FLASH: u64 = 0x2000_0000;
/// Where the data of the prelude starts in its flash image.
pub const DATA: u64 = 0x1_0000;
/// Where the RAM that QEMU overwrites is kept in the flash image.
pub const LOW_IN_FLASH: u64 = 0x10_0000;
/// The most bytes of RAM that the prelude puts back.
pub const LOW_MAX: u64 = 2 << 20;

/// The state of hart 0 at the start of a window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Start {
    /// The instructions that the hart had retired.
    pub instructions: u64,
    pub state: State,
}

fn privilege_of(value: u64) -> Result<Privilege, String> {
    match value {
        0 => Ok(Privilege::User),
        1 => Ok(Privilege::Supervisor),
        3 => Ok(Privilege::Machine),
        other => Err(format!("privilege {other}")),
    }
}

/// The named values of a state, in a stable order: the text of a window.
fn fields(state: &State) -> Vec<(String, u64)> {
    let c = &state.csr;
    let mut out = vec![
        ("pc".to_string(), state.pc),
        ("privilege".into(), state.privilege as u64),
        ("cycle".into(), state.cycle),
        ("instret".into(), state.instret),
        ("fcsr".into(), state.fcsr),
        ("mstatus".into(), state.mstatus),
    ];
    for (i, x) in state.x.iter().enumerate().skip(1) {
        out.push((format!("x{i}"), *x));
    }
    for (i, f) in state.f.iter().enumerate() {
        out.push((format!("f{i}"), *f));
    }
    for (name, value) in [
        ("medeleg", c.medeleg),
        ("mideleg", c.mideleg),
        ("mie", c.mie),
        ("mip", c.mip),
        ("mtvec", c.mtvec),
        ("mcounteren", c.mcounteren),
        ("menvcfg", c.menvcfg),
        ("mcountinhibit", c.mcountinhibit),
        ("mscratch", c.mscratch),
        ("mepc", c.mepc),
        ("mcause", c.mcause),
        ("mtval", c.mtval),
        ("stvec", c.stvec),
        ("scounteren", c.scounteren),
        ("senvcfg", c.senvcfg),
        ("sscratch", c.sscratch),
        ("sepc", c.sepc),
        ("scause", c.scause),
        ("stval", c.stval),
        ("satp", c.satp),
        ("mhartid", c.mhartid),
    ] {
        out.push((name.into(), value));
    }
    for (i, cfg) in c.pmpcfg.iter().enumerate() {
        out.push((format!("pmpcfg.{i}"), u64::from(*cfg)));
    }
    for (i, addr) in c.pmpaddr.iter().enumerate() {
        out.push((format!("pmpaddr.{i}"), *addr));
    }
    for i in 3..32 {
        out.push((format!("mhpmevent.{i}"), c.mhpmevent[i]));
        out.push((format!("mhpmcounter.{i}"), c.mhpmcounter[i]));
    }
    out
}

impl Start {
    pub fn to_text(&self) -> String {
        let mut text = format!("{MAGIC}\ninstructions {}\n", self.instructions);
        for (name, value) in fields(&self.state) {
            text += &format!("{name} {value:#x}\n");
        }
        text
    }

    pub fn from_text(text: &str) -> Result<Self, String> {
        let mut lines = text.lines();
        if lines.next() != Some(MAGIC) {
            return Err("not a riscv64 window".into());
        }
        let mut values = BTreeMap::new();
        for line in lines {
            let (name, value) = line
                .split_once(' ')
                .ok_or_else(|| format!("line {line:?}"))?;
            let value = match value.strip_prefix("0x") {
                Some(hex) => u64::from_str_radix(hex, 16),
                None => value.parse(),
            }
            .map_err(|e| format!("{name}: {e}"))?;
            values.insert(name.to_string(), value);
        }
        let get = |name: &str| {
            values
                .get(name)
                .copied()
                .ok_or_else(|| format!("the window has no {name}"))
        };
        let mut state = State {
            pc: get("pc")?,
            privilege: privilege_of(get("privilege")?)?,
            cycle: get("cycle")?,
            instret: get("instret")?,
            fcsr: get("fcsr")?,
            mstatus: get("mstatus")?,
            ..State::default()
        };
        for (i, x) in state.x.iter_mut().enumerate().skip(1) {
            *x = get(&format!("x{i}"))?;
        }
        for (i, f) in state.f.iter_mut().enumerate() {
            *f = get(&format!("f{i}"))?;
        }
        let c = &mut state.csr;
        c.medeleg = get("medeleg")?;
        c.mideleg = get("mideleg")?;
        c.mie = get("mie")?;
        c.mip = get("mip")?;
        c.mtvec = get("mtvec")?;
        c.mcounteren = get("mcounteren")?;
        c.menvcfg = get("menvcfg")?;
        c.mcountinhibit = get("mcountinhibit")?;
        c.mscratch = get("mscratch")?;
        c.mepc = get("mepc")?;
        c.mcause = get("mcause")?;
        c.mtval = get("mtval")?;
        c.stvec = get("stvec")?;
        c.scounteren = get("scounteren")?;
        c.senvcfg = get("senvcfg")?;
        c.sscratch = get("sscratch")?;
        c.sepc = get("sepc")?;
        c.scause = get("scause")?;
        c.stval = get("stval")?;
        c.satp = get("satp")?;
        c.mhartid = get("mhartid")?;
        for (i, cfg) in c.pmpcfg.iter_mut().enumerate() {
            *cfg = get(&format!("pmpcfg.{i}"))? as u8;
        }
        for (i, addr) in c.pmpaddr.iter_mut().enumerate() {
            *addr = get(&format!("pmpaddr.{i}"))?;
        }
        for i in 3..32 {
            c.mhpmevent[i] = get(&format!("mhpmevent.{i}"))?;
            c.mhpmcounter[i] = get(&format!("mhpmcounter.{i}"))?;
        }
        Ok(Self {
            instructions: get("instructions")?,
            state,
        })
    }

    /// `mstatus` as the prelude writes it before its `mret`: the mode of
    /// the window in MPP, its MIE in MPIE, and MIE clear.
    fn prelude_mstatus(&self) -> u64 {
        let s = self.state.mstatus;
        let mie = s >> 3 & 1;
        (s & !(MSTATUS_MIE | MSTATUS_MPIE | MSTATUS_MPP))
            | mie << 7
            | (self.state.privilege as u64) << 11
    }

    /// The state that the leader has after the prelude, and that the
    /// follower starts from: the window's, with the effects of the
    /// prelude's `mret` on `mstatus` and `mepc`.
    pub fn follower(&self) -> State {
        let mut state = self.state.clone();
        let written = self.prelude_mstatus();
        let mpie = written >> 7 & 1;
        let mut mstatus = (written & !(MSTATUS_MIE | MSTATUS_MPP)) | mpie << 3 | MSTATUS_MPIE;
        if self.state.privilege != Privilege::Machine {
            mstatus &= !MSTATUS_MPRV;
        }
        // SD says whether FS (or XS) is Dirty, as a write of `mstatus`
        // computes it.
        state.mstatus = crate::csr::with_sd(mstatus);
        state.csr.mepc = self.state.pc;
        state
    }
}

const MSTATUS_MIE: u64 = 1 << 3;
const MSTATUS_MPIE: u64 = 1 << 7;
const MSTATUS_MPP: u64 = 3 << 11;
const MSTATUS_MPRV: u64 = 1 << 17;

// ---- the prelude -------------------------------------------------------

const T0: u32 = 5;
const T1: u32 = 6;
const T2: u32 = 7;
const T3: u32 = 28;
const T6: u32 = 31;

fn i_type(opcode: u32, funct3: u32, rd: u32, rs1: u32, imm: i32) -> u32 {
    ((imm as u32 & 0xfff) << 20) | rs1 << 15 | funct3 << 12 | rd << 7 | opcode
}

fn s_type(funct3: u32, rs2: u32, rs1: u32, imm: i32, opcode: u32) -> u32 {
    let imm = imm as u32;
    ((imm >> 5) & 0x7f) << 25 | rs2 << 20 | rs1 << 15 | funct3 << 12 | (imm & 0x1f) << 7 | opcode
}

fn lui(rd: u32, imm: u32) -> u32 {
    imm << 12 | rd << 7 | 0x37
}

fn addi(rd: u32, rs1: u32, imm: i32) -> u32 {
    i_type(0x13, 0, rd, rs1, imm)
}

fn ld(rd: u32, rs1: u32, imm: i32) -> u32 {
    i_type(0x03, 3, rd, rs1, imm)
}

fn sd(rs2: u32, rs1: u32, imm: i32) -> u32 {
    s_type(3, rs2, rs1, imm, 0x23)
}

fn fld(rd: u32, rs1: u32, imm: i32) -> u32 {
    i_type(0x07, 3, rd, rs1, imm)
}

/// `csrrw x0, csr, rs1`
fn csrw(csr: u16, rs1: u32) -> u32 {
    i_type(0x73, 1, 0, rs1, i32::from(csr))
}

/// `csrrs x0, csr, rs1`
fn csrs(csr: u16, rs1: u32) -> u32 {
    i_type(0x73, 2, 0, rs1, i32::from(csr))
}

fn bne(rs1: u32, rs2: u32, offset: i32) -> u32 {
    let imm = offset as u32;
    ((imm >> 12) & 1) << 31
        | ((imm >> 5) & 0x3f) << 25
        | rs2 << 20
        | rs1 << 15
        | 1 << 12
        | ((imm >> 1) & 0xf) << 8
        | ((imm >> 11) & 1) << 7
        | 0x63
}

const MRET: u32 = 0x3020_0073;

/// `mtimecmp` of hart 0 in the leader's CLINT.
pub const CLINT_MTIMECMP: u64 = 0x0200_4000;

/// The counter-enable bits of the counters that the leader's hart has:
/// `cycle`, `time`, `instret` and the counters 3 to 18.
const QEMU_COUNTERS: u64 = (1 << (QEMU_LAST_COUNTER + 1)) - 1;

/// The last hardware counter of the leader's hart.
const QEMU_LAST_COUNTER: u16 = 18;

/// The CSRs that the prelude writes from a window, in its order: the PMP
/// addresses before their configuration, `mip` and `mie` late, `mepc` and
/// `mstatus` last.
fn csr_values(start: &Start) -> Vec<(u16, u64)> {
    let s = &start.state;
    let c = &s.csr;
    let mut out = vec![
        (0x30a, c.menvcfg),
        (0x10a, c.senvcfg),
        (0x302, c.medeleg),
        (0x303, c.mideleg),
        (0x305, c.mtvec),
        (0x105, c.stvec),
        (0x306, c.mcounteren),
        (0x106, c.scounteren),
        (0x320, c.mcountinhibit),
        (0x340, c.mscratch),
        (0x140, c.sscratch),
        (0x342, c.mcause),
        (0x343, c.mtval),
        (0x141, c.sepc),
        (0x142, c.scause),
        (0x143, c.stval),
        (0x180, c.satp),
        (0xb00, s.cycle),
        (0xb02, s.instret),
    ];
    // QEMU's hart has the counters 3 to 18 (OpenSBI reports 16): a write
    // of a higher one is an Illegal Instruction there. Ours has 3 to 31.
    for i in 3..=QEMU_LAST_COUNTER {
        out.push((0x320 + i, c.mhpmevent[usize::from(i)]));
        out.push((0xb00 + i, c.mhpmcounter[usize::from(i)]));
    }
    for (i, addr) in c.pmpaddr.iter().enumerate() {
        out.push((0x3b0 + i as u16, *addr));
    }
    let pack = |cfg: &[u8]| {
        cfg.iter()
            .enumerate()
            .fold(0u64, |word, (i, byte)| word | u64::from(*byte) << (8 * i))
    };
    out.push((0x3a0, pack(&c.pmpcfg[..8])));
    out.push((0x3a2, pack(&c.pmpcfg[8..])));
    out.push((0x344, c.mip));
    out.push((0x304, c.mie));
    out.push((0x341, s.pc));
    out.push((0x300, start.prelude_mstatus()));
    out
}

/// The flash image of the leader for the window `start`: the prelude, its
/// data, and the bytes `low` that go back to RAM at `low_at`. With
/// `mtimecmp`, the prelude writes all ones there: the leader's CLINT timer
/// of hart 0 ([`CLINT_MTIMECMP`]), which would interrupt at the `mret`.
pub fn prelude(
    start: &Start,
    low: &[u8],
    low_at: u64,
    mtimecmp: Option<u64>,
) -> Result<Vec<u8>, String> {
    if low.len() as u64 > LOW_MAX || !low.len().is_multiple_of(8) || low.is_empty() {
        return Err("the RAM that the prelude puts back is 8 to 2 MiB, whole words".into());
    }
    let s = &start.state;
    // The data: x0 to x31, f0 to f31, fcsr, the copy's source, destination
    // and count, then the CSRs.
    let mut data: Vec<u64> = s.x.to_vec();
    data.extend_from_slice(&s.f);
    let fcsr_at = data.len();
    data.push(s.fcsr);
    let copy_at = data.len();
    data.push(FLASH + LOW_IN_FLASH);
    data.push(low_at);
    data.push(low.len() as u64 / 8);
    let writes = csr_values(start);
    let csr_at = data.len();
    data.extend(writes.iter().map(|(_, value)| *value));
    if 8 * data.len() > 2047 {
        return Err("the data of the prelude does not fit its loads".into());
    }
    let at = |slot: usize| (8 * slot) as i32;

    let mut code = vec![
        lui(T6, ((FLASH + DATA) >> 12) as u32),
        // FS on, for the FP loads.
        lui(T0, 6),
        csrs(0x300, T0),
    ];
    for i in 0..32 {
        code.push(fld(i, T6, at(32 + i as usize)));
    }
    code.extend([ld(T0, T6, at(fcsr_at)), csrw(0x003, T0)]);
    // The copy of the RAM that QEMU wrote, a word at a time.
    code.extend([
        ld(T0, T6, at(copy_at)),
        ld(T1, T6, at(copy_at + 1)),
        ld(T2, T6, at(copy_at + 2)),
        ld(T3, T0, 0),
        sd(T3, T1, 0),
        addi(T0, T0, 8),
        addi(T1, T1, 8),
        addi(T2, T2, -1),
        bne(T2, 0, -20),
    ]);
    // The leader's CLINT timer off: `mtimecmp` of hart 0 at its most, so
    // that no machine timer interrupt waits at the `mret`.
    if let Some(mtimecmp) = mtimecmp {
        code.extend([
            lui(T0, (mtimecmp >> 12) as u32),
            addi(T1, 0, -1),
            sd(T1, T0, (mtimecmp & 0xfff) as i32),
        ]);
    }
    for (index, (csr, _)) in writes.iter().enumerate() {
        code.extend([ld(T0, T6, at(csr_at + index)), csrw(*csr, T0)]);
    }
    for i in 1..31 {
        code.push(ld(i, T6, at(i as usize)));
    }
    code.push(ld(T6, T6, at(31)));
    code.push(MRET);

    let mut image = vec![0u8; (LOW_IN_FLASH as usize) + low.len()];
    for (i, word) in code.iter().enumerate() {
        image[4 * i..4 * i + 4].copy_from_slice(&word.to_le_bytes());
    }
    if 4 * code.len() > DATA as usize {
        return Err("the prelude does not fit before its data".into());
    }
    for (i, value) in data.iter().enumerate() {
        let at = DATA as usize + 8 * i;
        image[at..at + 8].copy_from_slice(&value.to_le_bytes());
    }
    image[LOW_IN_FLASH as usize..].copy_from_slice(low);
    Ok(image)
}

// ---- the stream of the leader -------------------------------------------

/// The registers of each instruction record, by the names of QEMU's plugin
/// API: x1 to x31, f0 to f31, then the rest of [`COMPARED`].
pub const X_NAMES: [&str; 31] = [
    "ra", "sp", "gp", "tp", "t0", "t1", "t2", "fp", "s1", "a0", "a1", "a2", "a3", "a4", "a5", "a6",
    "a7", "s2", "s3", "s4", "s5", "s6", "s7", "s8", "s9", "s10", "s11", "t3", "t4", "t5", "t6",
];
pub const F_NAMES: [&str; 32] = [
    "ft0", "ft1", "ft2", "ft3", "ft4", "ft5", "ft6", "ft7", "fs0", "fs1", "fa0", "fa1", "fa2",
    "fa3", "fa4", "fa5", "fa6", "fa7", "fs2", "fs3", "fs4", "fs5", "fs6", "fs7", "fs8", "fs9",
    "fs10", "fs11", "ft8", "ft9", "ft10", "ft11",
];
/// The other registers that a window compares before every instruction.
pub const COMPARED: [&str; 19] = [
    "priv",
    "fcsr",
    "mstatus",
    "mepc",
    "mcause",
    "mtval",
    "mscratch",
    "mtvec",
    "medeleg",
    "mideleg",
    "mie",
    "mcounteren",
    "sepc",
    "scause",
    "stval",
    "sscratch",
    "stvec",
    "satp",
    "scounteren",
];

/// The `regs=` argument of the plugin.
pub fn plugin_registers() -> String {
    X_NAMES
        .iter()
        .chain(F_NAMES.iter())
        .chain(COMPARED.iter())
        .copied()
        .collect::<Vec<_>>()
        .join(":")
}

/// The values of [`COMPARED`] in our state.
fn compared(state: &State) -> [u64; 19] {
    let c = &state.csr;
    [
        state.privilege as u64,
        state.fcsr,
        state.mstatus,
        c.mepc,
        c.mcause,
        c.mtval,
        c.mscratch,
        c.mtvec,
        c.medeleg,
        c.mideleg,
        c.mie,
        c.mcounteren,
        c.sepc,
        c.scause,
        c.stval,
        c.sscratch,
        c.stvec,
        c.satp,
        c.scounteren,
    ]
}

/// One record of the leader's stream. A record lives until the next one
/// is read, millions a second: the large variant is not boxed.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum Record {
    /// Before an instruction: its first 32 bits, its PC, and the registers.
    Instruction {
        encoding: u32,
        pc: u64,
        x: [u64; 31],
        f: [u64; 32],
        compared: [u64; 19],
    },
    Write {
        size: u32,
        address: u64,
        value: u64,
    },
    /// A trap: 1 an interrupt, 2 an exception, 4 a host call.
    Discontinuity {
        kind: u32,
        from: u64,
        to: u64,
    },
    /// A load that a device answered.
    DeviceRead {
        address: u64,
    },
}

/// A reader of the stream.
pub struct Stream<R> {
    reader: R,
    count: usize,
    /// Print this many more records to standard error, for a look at a
    /// window that does not start.
    pub trace: usize,
}

fn read_exact<R: std::io::Read>(reader: &mut R, bytes: &mut [u8]) -> Result<bool, String> {
    let mut at = 0;
    while at < bytes.len() {
        match reader.read(&mut bytes[at..]) {
            Ok(0) if at == 0 => return Ok(false),
            Ok(0) => return Err("the stream ends inside a record".into()),
            Ok(n) => at += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(true)
}

impl<R: std::io::Read> Stream<R> {
    pub fn new(mut reader: R) -> Result<Self, String> {
        let mut header = [0u8; 16];
        if !read_exact(&mut reader, &mut header)? || &header[..8] != b"RV64LCK1" {
            return Err("not a stream of rv64lock".into());
        }
        let count = u32::from_le_bytes(header[12..16].try_into().unwrap()) as usize;
        if count != 31 + 32 + COMPARED.len() {
            return Err(format!("the stream has {count} registers"));
        }
        Ok(Self {
            reader,
            count,
            trace: 0,
        })
    }

    /// The next record, or `None` at the end of the stream.
    pub fn next_record(&mut self) -> Result<Option<Record>, String> {
        let record = self.read_record()?;
        if self.trace > 0 {
            self.trace -= 1;
            match &record {
                Some(Record::Instruction {
                    encoding,
                    pc,
                    compared,
                    ..
                }) => eprintln!("insn {pc:#x} {encoding:#010x} priv {}", compared[0]),
                other => eprintln!("{other:?}"),
            }
        }
        Ok(record)
    }

    fn read_record(&mut self) -> Result<Option<Record>, String> {
        let mut head = [0u8; 8];
        if !read_exact(&mut self.reader, &mut head)? {
            return Ok(None);
        }
        let tag = u32::from_le_bytes(head[..4].try_into().unwrap());
        let second = u32::from_le_bytes(head[4..].try_into().unwrap());
        let words = |reader: &mut R, n: usize| -> Result<Vec<u64>, String> {
            let mut bytes = vec![0u8; 8 * n];
            if !read_exact(reader, &mut bytes)? {
                return Err("the stream ends inside a record".into());
            }
            Ok(bytes
                .chunks(8)
                .map(|w| u64::from_le_bytes(w.try_into().unwrap()))
                .collect())
        };
        Ok(Some(match tag {
            1 => {
                let w = words(&mut self.reader, 1 + self.count)?;
                Record::Instruction {
                    encoding: second,
                    pc: w[0],
                    x: w[1..32].try_into().unwrap(),
                    f: w[32..64].try_into().unwrap(),
                    compared: w[64..].try_into().unwrap(),
                }
            }
            2 => {
                let w = words(&mut self.reader, 2)?;
                Record::Write {
                    size: second,
                    address: w[0],
                    value: w[1],
                }
            }
            3 => {
                let w = words(&mut self.reader, 2)?;
                Record::Discontinuity {
                    kind: second,
                    from: w[0],
                    to: w[1],
                }
            }
            4 => {
                let w = words(&mut self.reader, 2)?;
                Record::DeviceRead { address: w[0] }
            }
            other => return Err(format!("record tag {other}")),
        }))
    }
}

// ---- the follower ------------------------------------------------------

/// Why a window ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    Budget,
    /// The leader's stream ended.
    Stream,
    Wfi,
    Interrupt,
    /// An access that RAM does not answer: the address, and the PC of the
    /// instruction.
    Device {
        address: u64,
        pc: u64,
    },
    /// The first difference: what differs, before the instruction at `pc`.
    Difference {
        pc: u64,
        what: String,
    },
}

/// What a window did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    /// The instructions compared.
    pub compared: u64,
    pub end: End,
    /// The reads whose value was adopted from the leader, by CSR name.
    pub adopted: BTreeMap<String, u64>,
}

/// The CSR that an instruction reads into a register, when it reads one
/// whose value comes from the leader: `(rd, name)`.
fn adopted_read(encoding: u32) -> Option<(usize, &'static str)> {
    if encoding & 0x7f != 0x73 || encoding >> 12 & 7 == 0 || encoding >> 12 & 7 == 4 {
        return None;
    }
    let rd = (encoding >> 7 & 31) as usize;
    let csr = (encoding >> 20) as u16;
    let name = match csr {
        0xc00 => "cycle",
        0xc01 => "time",
        0xc02 => "instret",
        0xc03..=0xc1f => "hpmcounter",
        0xb00 => "mcycle",
        0xb02 => "minstret",
        0xb03..=0xb1f => "mhpmcounter",
        0x344 => "mip",
        0x144 => "sip",
        0x301 => "misa",
        _ => return None,
    };
    (rd != 0).then_some((rd, name))
}

/// Follow the leader's stream from `start` on `memory`, at most `budget`
/// instructions.
pub fn follow<R: std::io::Read>(
    start: &Start,
    memory: FlatMemory,
    stream: &mut Stream<R>,
    budget: u64,
) -> Result<Outcome, String> {
    let ram = (memory.base, memory.base + memory.bytes().len() as u64);
    let mut cpu = Cpu::new(memory);
    cpu.state = start.follower();
    let mut outcome = Outcome {
        compared: 0,
        end: End::Stream,
        adopted: BTreeMap::new(),
    };
    // A window whose first instruction is outside RAM without translation
    // (EDK2's PEI runs from the flash) has nothing to follow: the leader's
    // flash holds the prelude.
    let bare = cpu.state.privilege == Privilege::Machine || cpu.state.csr.satp >> 60 == 0;
    if bare && !(ram.0..ram.1).contains(&cpu.state.pc) {
        outcome.end = End::Device {
            address: cpu.state.pc,
            pc: cpu.state.pc,
        };
        return Ok(outcome);
    }
    // The register to take from the leader at the next record.
    let mut adopt: Option<(usize, &'static str)> = None;
    // The leader runs its reset ROM and the prelude first: the window
    // starts at its first instruction outside them.
    let in_prelude = |pc: u64| {
        (0x1000..0x2000).contains(&pc) || (FLASH..FLASH + LOW_IN_FLASH + LOW_MAX).contains(&pc)
    };
    let mut started = false;
    let mut last_pc = 0;
    // The last changes of `satp` and `sfence.vma`s, for the text of a
    // difference of translation (C10).
    let mut fences: std::collections::VecDeque<String> = std::collections::VecDeque::new();
    let end = loop {
        let record = match stream.next_record()? {
            None => break End::Stream,
            Some(record) => record,
        };
        if !started {
            match record {
                // The leader's own devices: nothing of ours to follow.
                Record::Discontinuity { kind: 1, .. } => break End::Interrupt,
                Record::Instruction { pc, .. } if !in_prelude(pc) => started = true,
                _ => continue,
            }
        }
        let (encoding, pc, x, f, theirs) = match record {
            Record::Instruction {
                encoding,
                pc,
                x,
                f,
                compared,
            } => (encoding, pc, x, f, compared),
            Record::Discontinuity { kind: 1, .. } => break End::Interrupt,
            Record::DeviceRead { address } => {
                break End::Device {
                    address,
                    pc: last_pc,
                };
            }
            Record::Write { .. } | Record::Discontinuity { .. } => continue,
        };
        if let Some((rd, name)) = adopt.take() {
            cpu.state.x[rd] = x[rd - 1];
            *outcome.adopted.entry(name.to_string()).or_default() += 1;
        }
        let mut what = differences(&cpu.state, pc, &x, &f, &theirs);
        // The leader reports an instruction whose fetch faults as the first
        // instruction of the trap handler, after the instruction before it.
        // The follower takes that fault at its next step: it takes it now
        // and compares again (C10).
        if !what.is_empty()
            && let (Some(cause), Some(tval)) = (
                COMPARED.iter().position(|name| *name == "scause"),
                COMPARED.iter().position(|name| *name == "stval"),
            )
            && matches!(theirs[cause], 1 | 12)
            && theirs[tval] == cpu.state.pc
            && cpu.state.pc != pc
        {
            cpu.step();
            *outcome
                .adopted
                .entry("fetch fault".to_string())
                .or_default() += 1;
            what = differences(&cpu.state, pc, &x, &f, &theirs);
        }
        let state = &cpu.state;
        if !what.is_empty() {
            // Where the leader took a page fault and the follower did not:
            // the leaf that the page table holds now for its address, which
            // says whether the follower ran on a translation that it had
            // cached (C10).
            if let (Some(cause), Some(tval)) = (
                COMPARED.iter().position(|name| *name == "scause"),
                COMPARED.iter().position(|name| *name == "stval"),
            ) && matches!(theirs[cause], 12 | 13 | 15)
                && compared(state)[cause] != theirs[cause]
            {
                what.push(leaf_report(&cpu.memory, state.csr.satp, theirs[tval]));
                what.push(format!(
                    "the last changes of translation: {}",
                    fences.iter().cloned().collect::<Vec<_>>().join("; ")
                ));
            }
            break End::Difference {
                pc,
                what: what.join(", "),
            };
        }
        if outcome.compared >= budget {
            break End::Budget;
        }
        if encoding == 0x1050_0073 {
            break End::Wfi;
        }
        outcome.compared += 1;
        last_pc = pc;
        let cause = (cpu.state.csr.mcause, cpu.state.csr.scause);
        let (mepc, sepc) = (cpu.state.csr.mepc, cpu.state.csr.sepc);
        let satp = cpu.state.csr.satp;
        let fence = (encoding & 0xfe00_7fff == 0x1200_0073).then(|| {
            let register = |at: u32| match encoding >> at & 0x1f {
                0 => None,
                r => Some(cpu.state.x[r as usize]),
            };
            (register(15), register(20))
        });
        cpu.step();
        if let Some((address, asid)) = fence {
            fences.push_back(format!(
                "sfence.vma {address:x?} {asid:x?} at {pc:#x} after {}",
                outcome.compared
            ));
        }
        if cpu.state.csr.satp != satp {
            fences.push_back(format!(
                "satp {:#x} at {pc:#x} after {}",
                cpu.state.csr.satp, outcome.compared
            ));
        }
        while fences.len() > 12 {
            fences.pop_front();
        }
        adopt = adopted_read(encoding);
        // An access fault outside RAM: a device that the follower lacks.
        let c = &cpu.state.csr;
        let took = |cause: u64, epc: u64, tval: u64, before: (u64, u64)| {
            (cause, epc) != before && matches!(cause, 1 | 5 | 7) && !(ram.0..ram.1).contains(&tval)
        };
        if took(c.mcause, c.mepc, c.mtval, (cause.0, mepc)) {
            break End::Device {
                address: c.mtval,
                pc,
            };
        }
        if took(c.scause, c.sepc, c.stval, (cause.1, sepc)) {
            break End::Device {
                address: c.stval,
                pc,
            };
        }
    };
    outcome.end = end;
    Ok(outcome)
}

/// What differs between the follower's `state` and the leader's record.
fn differences(state: &State, pc: u64, x: &[u64], f: &[u64], theirs: &[u64]) -> Vec<String> {
    let mut what = Vec::new();
    if state.pc != pc {
        what.push(format!("pc ours {:#x} theirs {pc:#x}", state.pc));
    }
    for (i, (ours, theirs)) in state.x[1..].iter().zip(x).enumerate() {
        if ours != theirs {
            what.push(format!("x{} ours {ours:#x} theirs {theirs:#x}", i + 1));
        }
    }
    for (i, (ours, theirs)) in state.f.iter().zip(f).enumerate() {
        if ours != theirs {
            what.push(format!("f{i} ours {ours:#x} theirs {theirs:#x}"));
        }
    }
    for (i, ours) in compared(state).iter().enumerate() {
        // QEMU's `priv` holds the mode in its low two bits.
        let theirs = if i == 0 { theirs[i] & 3 } else { theirs[i] };
        // The enables of counters that QEMU's hart does not have read
        // zero there (R3).
        let ours = match COMPARED[i] {
            "mcounteren" | "scounteren" => *ours & QEMU_COUNTERS,
            _ => *ours,
        };
        if ours != theirs {
            what.push(format!("{} ours {ours:#x} theirs {theirs:#x}", COMPARED[i]));
        }
    }
    what
}

/// The leaf of the page table of `satp` (Sv39 or Sv48) for `address`, as
/// the text of a difference.
fn leaf_report(memory: &FlatMemory, satp: u64, address: u64) -> String {
    let levels = match satp >> 60 {
        8 => 3,
        9 => 4,
        _ => return format!("satp {satp:#x} translates nothing"),
    };
    let mut table = (satp & ((1 << 44) - 1)) << 12;
    for level in (0..levels).rev() {
        let index = (address >> (12 + 9 * level)) & 0x1ff;
        let at = table + index * 8;
        let Some(bytes) = at
            .checked_sub(memory.base)
            .and_then(|offset| memory.bytes().get(offset as usize..offset as usize + 8))
        else {
            return format!("the table entry of {address:#x} at {at:#x} is outside RAM");
        };
        let pte = u64::from_le_bytes(bytes.try_into().expect("eight bytes"));
        if pte & 1 == 0 || pte & 0xe != 0 {
            return format!(
                "the page table now holds {pte:#x} at {at:#x} (level {level}) for {address:#x}"
            );
        }
        table = (pte >> 10 & ((1 << 44) - 1)) << 12;
    }
    format!("no leaf for {address:#x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_reads_back_what_it_wrote() {
        let mut state = State {
            pc: 0xffff_ffff_8000_1234,
            privilege: Privilege::Supervisor,
            ..State::default()
        };
        state.x[5] = 7;
        state.f[31] = 0xffff_ffff_3f80_0000;
        state.csr.satp = 9 << 60 | 0x1234;
        state.csr.pmpcfg[3] = 0x1f;
        state.csr.mhpmevent[31] = 4;
        let start = Start {
            instructions: 1000,
            state,
        };
        assert_eq!(Start::from_text(&start.to_text()).unwrap(), start);
    }

    #[test]
    fn the_follower_starts_where_the_prelude_mret_leaves() {
        let mut state = State {
            pc: 0x8020_0000,
            privilege: Privilege::Supervisor,
            ..State::default()
        };
        // MIE set, MPIE clear, MPP M, SIE set.
        state.mstatus |= MSTATUS_MIE | MSTATUS_MPP | 2;
        let start = Start {
            instructions: 0,
            state,
        };
        let follower = start.follower();
        assert_eq!(follower.mstatus & MSTATUS_MIE, MSTATUS_MIE);
        assert_eq!(follower.mstatus & MSTATUS_MPIE, MSTATUS_MPIE);
        assert_eq!(follower.mstatus & MSTATUS_MPP, 0);
        assert_eq!(follower.mstatus & 2, 2);
        assert_eq!(follower.csr.mepc, 0x8020_0000);
    }

    #[test]
    fn the_prelude_puts_the_state_back_on_our_hart() {
        // Run the prelude on this core, from QEMU's reset state, and compare
        // with the follower's start.
        let mut state = State {
            pc: FLASH + 0x4000,
            privilege: Privilege::Supervisor,
            fcsr: 0x41,
            ..State::default()
        };
        for (i, (x, f)) in state.x.iter_mut().zip(&mut state.f).enumerate().skip(1) {
            *x = 0x1111 * i as u64;
            *f = 0xffff_ffff_0000_0000 | i as u64;
        }
        state.mstatus |= 3 << 13 | 1 << 18;
        state.csr.medeleg = 0xb109;
        state.csr.mideleg = 0x222;
        state.csr.stvec = FLASH + 0x5000;
        state.csr.sscratch = 77;
        state.csr.pmpaddr[0] = u64::MAX >> 10;
        state.csr.pmpcfg[0] = 0x1f;
        let start = Start {
            instructions: 5,
            state,
        };
        // The copy lands in the flash itself here: one flat memory of 32
        // MiB holds all of it.
        let low_at = FLASH + (16 << 20);
        let low = vec![0xabu8; 4096];
        let image = prelude(&start, &low, low_at, None).unwrap();
        let mut flash = vec![0u8; 32 << 20];
        flash[..image.len()].copy_from_slice(&image);
        let mut cpu = Cpu::new(FlatMemory::new(FLASH, flash));
        cpu.state = State {
            pc: FLASH,
            ..State::default()
        };
        while cpu.state.privilege == Privilege::Machine {
            assert!(cpu.step().is_none());
        }
        let mut expected = start.follower();
        // What the prelude's own steps count.
        expected.cycle = cpu.state.cycle;
        expected.instret = cpu.state.instret;
        assert_eq!(cpu.state, expected);
        let ram = &cpu.memory.bytes()[(low_at - FLASH) as usize..][..4096];
        assert!(ram.iter().all(|byte| *byte == 0xab));
    }
}
