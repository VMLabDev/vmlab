//! Whole-machine debugger requests and bounded replies: x86 on KVM, and
//! the emulated aarch64 CPUs of the `virt` machine.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::control::RunState;

pub const MEMORY_LIMIT: usize = 64 * 1024;
pub const SEARCH_LIMIT: usize = 16 * 1024 * 1024;
pub const MATCH_LIMIT: usize = 1024;
pub const GENERAL_REGISTERS: [&str; 18] = [
    "rax", "rbx", "rcx", "rdx", "rsi", "rdi", "rbp", "rsp", "r8", "r9", "r10", "r11", "r12", "r13",
    "r14", "r15", "rip", "rflags",
];
pub const SEGMENT_REGISTERS: [&str; 6] = ["cs", "ss", "ds", "es", "fs", "gs"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AddressSpace {
    Physical,
    /// A linear address in this vCPU's current page-table context.
    Virtual {
        vcpu: u8,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BreakpointKind {
    Execute,
    Write,
    ReadWrite,
}

/// Hardware breakpoints use linear addresses on every vCPU. x86 has four slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Breakpoint {
    pub address: u64,
    pub length: u8,
    pub kind: BreakpointKind,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct X86Registers {
    /// Ordered by GENERAL_REGISTERS.
    pub general: [u64; 18],
    /// Ordered by SEGMENT_REGISTERS.
    pub segments: [u32; 6],
    pub st: [[u8; 10]; 8],
    pub fcw: u16,
    pub fsw: u16,
    pub ftw: u8,
    pub fop: u16,
    pub fip: u64,
    pub fdp: u64,
    pub xmm: [[u8; 16]; 16],
    pub mxcsr: u32,
    /// System registers and segment bases, for inspection and named edits.
    pub system: BTreeMap<String, u64>,
}

/// The registers of an emulated aarch64 vCPU. `SetRegisters` names them
/// `x0` to `x30`, `sp` (the stack pointer of the current level), `pc`,
/// `cpsr`, `fpcr`, `fpsr` and the names of `system`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Aarch64Registers {
    pub x: [u64; 31],
    pub sp: u64,
    pub pc: u64,
    /// PSTATE in the layout of an SPSR.
    pub cpsr: u32,
    pub v: [[u8; 16]; 32],
    pub fpcr: u32,
    pub fpsr: u32,
    /// The stack pointers of each level and the system registers.
    pub system: BTreeMap<String, u64>,
    /// The instructions that the vCPU has run since its process started.
    /// Read only: `SetRegisters` does not name it. The boot MIPS of the
    /// bench divide it by the time to agent ready.
    #[serde(default)]
    pub instructions: u64,
}

/// The registers of a riscv64 hart (phase 3b, card C9). `SetRegisters`
/// names `x1` to `x31`, `pc`, `f0` to `f31`, `privilege` and the CSRs of
/// `csr`, each written as a write of the guest makes it, with the bits that
/// the CSR holds.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Riscv64Registers {
    /// `x0` to `x31`; `x0` reads zero.
    pub x: [u64; 32],
    pub pc: u64,
    /// The privilege mode by its encoding: 0 U, 1 S, 3 M.
    pub privilege: u8,
    /// `f0` to `f31`, raw: a single is NaN-boxed.
    pub f: [u64; 32],
    /// The CSRs by name, as an M-mode read gives them.
    pub csr: BTreeMap<String, u64>,
    /// The instructions that the hart has retired. Read only.
    #[serde(default)]
    pub instructions: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum StopReason {
    Pause,
    Step,
    Breakpoint { breakpoint: Breakpoint },
    SoftwareBreakpoint,
    DebugException,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DebugStop {
    pub sequence: u64,
    pub vcpu: u8,
    pub pc: u64,
    #[serde(flatten)]
    pub reason: StopReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DebugStatus {
    pub state: RunState,
    pub stepping: bool,
    pub vcpus: Vec<u8>,
    pub breakpoints: Vec<Breakpoint>,
    pub stop: Option<DebugStop>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum DebugRequest {
    Status,
    /// Stop all vCPUs and wait for pending KVM exits to complete.
    Pause,
    Continue,
    ContinueVcpus {
        vcpus: Vec<u8>,
    },
    Step {
        vcpu: u8,
    },
    /// Remove host debugger state. Does not undo intentional guest edits.
    Detach {
        resume: bool,
    },
    ReadMemory {
        space: AddressSpace,
        address: u64,
        length: usize,
    },
    WriteMemory {
        space: AddressSpace,
        address: u64,
        data: Vec<u8>,
    },
    SearchMemory {
        space: AddressSpace,
        address: u64,
        length: usize,
        pattern: Vec<u8>,
    },
    ReadRegisters {
        vcpu: u8,
    },
    WriteRegisters {
        vcpu: u8,
        registers: Box<X86Registers>,
    },
    SetRegisters {
        vcpu: u8,
        values: BTreeMap<String, u64>,
    },
    AddBreakpoint {
        breakpoint: Breakpoint,
    },
    RemoveBreakpoint {
        breakpoint: Breakpoint,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum DebugResponse {
    Status {
        status: DebugStatus,
    },
    Memory {
        data: Vec<u8>,
    },
    Matches {
        addresses: Vec<u64>,
        truncated: bool,
    },
    Registers {
        vcpu: u8,
        registers: Box<X86Registers>,
    },
    /// `ReadRegisters` on an emulated aarch64 vCPU.
    Aarch64Registers {
        vcpu: u8,
        registers: Box<Aarch64Registers>,
    },
    /// `ReadRegisters` on a riscv64 hart.
    Riscv64Registers {
        vcpu: u8,
        registers: Box<Riscv64Registers>,
    },
    Done,
}
