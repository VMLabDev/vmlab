//! The riscv64 CPU core of vmlab-hv (phase 3b, DESIGN.md G1).
//!
//! Card C1 holds the decoder of all of G2 (`decode`, `compressed`), the
//! state and the builder, the lifters of the integer group, the branches,
//! the jumps and the flat loads and stores (`lift`), a small run loop in
//! M-mode over the block form (`exec`), and the tools of the instruction
//! lockstep against the Sail model (`oracle`, DESIGN.md O1). Card C2 adds
//! the A extension to the loop (`exec`, G9) and the memory group to the
//! lockstep. Card C3 adds the FP registers, `fcsr` and FS, the lifters of F
//! and D and their SoftFloat helpers (`helpers`).
//!
//! Sources: L1 (sail-riscv, BSD-2-Clause, read as the specification; see
//! `THIRD_PARTY_NOTICES`) and L2 (the RISC-V Instruction Set Manual,
//! CC-BY-4.0). Not read and not used: QEMU's `target/riscv`, `fpu`, `tcg`
//! and `accel/tcg` (X1), Unicorn and every GPL emulator (X2).

pub mod compressed;
pub mod decode;
pub mod exec;
pub mod helpers;
pub mod lift;
pub mod oracle;
pub mod state;

pub use exec::{Cpu, Exit, FetchFault};
pub use lift::Stop;
pub use state::{Privilege, State};
