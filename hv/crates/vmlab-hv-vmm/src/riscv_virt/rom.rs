//! The reset ROM of the riscv64 `virt` machine and where the device tree
//! goes (phase 3b, DESIGN.md V3).
//!
//! Every hart starts at 0x1000. The ROM sets `a0` to the hart's
//! `mhartid`, `a1` to the address of the device tree and `a2` to the
//! address of a `fw_dynamic_info` record, and jumps to the SBI firmware at
//! the base of RAM in M-mode. The record (OpenSBI's `fw_dynamic`
//! documentation, L4) names the next stage: the first flash bank, in
//! S-mode.
//!
//! What QEMU 11.1.3 puts there was read from a running QEMU through qtest
//! (`docs/hwref/riscv-virt-machine.json`, L10): the same registers, the
//! record of version 2 with the boot hart 0, and the tree at the last
//! 2 MiB boundary below the end of RAM that leaves room for it. The
//! instructions are encoded here from the opcode tables of the RISC-V
//! manual (L2). No QEMU source was read.

use super::map;

/// Where every hart starts.
pub const RESET_VECTOR: u64 = 0x1000;
/// The bytes of the ROM region.
pub const ROM_SIZE: u64 = 0x1000;

/// `fw_dynamic_info`: "OSBI" and the version of the record.
const FW_DYNAMIC_MAGIC: u64 = 0x4942_534f;
const FW_DYNAMIC_VERSION: u64 = 2;
/// The next mode: S.
const NEXT_MODE_S: u64 = 1;

const T0: u32 = 5;
const A0: u32 = 10;
const A1: u32 = 11;
const A2: u32 = 12;
const CSR_MHARTID: u32 = 0xf14;

fn i_type(opcode: u32, funct3: u32, rd: u32, rs1: u32, imm: u32) -> u32 {
    (imm & 0xfff) << 20 | rs1 << 15 | funct3 << 12 | rd << 7 | opcode
}

fn auipc(rd: u32, imm: u32) -> u32 {
    imm << 12 | rd << 7 | 0x17
}

fn addi(rd: u32, rs1: u32, imm: u32) -> u32 {
    i_type(0x13, 0, rd, rs1, imm)
}

fn ld(rd: u32, rs1: u32, imm: u32) -> u32 {
    i_type(0x03, 3, rd, rs1, imm)
}

fn csrr(rd: u32, csr: u32) -> u32 {
    // `csrrs rd, csr, x0`
    i_type(0x73, 2, rd, 0, csr)
}

fn jr(rs1: u32) -> u32 {
    i_type(0x67, 0, 0, rs1, 0)
}

/// Where the device tree of `size` bytes goes in RAM of `ram_size` bytes:
/// below the end of RAM, at a 2 MiB boundary.
pub fn dtb_address(ram_size: u64, size: usize) -> u64 {
    let end = map::RAM_BASE + ram_size;
    (end - size as u64) & !((2 << 20) - 1)
}

/// The words of the ROM for a tree at `dtb`, the SBI firmware at
/// `entry`, and the next stage at `next`.
pub fn words(dtb: u64, entry: u64, next: u64) -> Vec<u32> {
    // The code is six instructions; the two addresses and the record
    // follow, each at an 8-byte boundary.
    const ENTRY: u32 = 0x18;
    const DTB: u32 = 0x20;
    const INFO: u32 = 0x28;
    let mut words = vec![
        auipc(T0, 0),
        addi(A2, T0, INFO),
        csrr(A0, CSR_MHARTID),
        ld(A1, T0, DTB),
        ld(T0, T0, ENTRY),
        jr(T0),
    ];
    for value in [
        entry,
        dtb,
        FW_DYNAMIC_MAGIC,
        FW_DYNAMIC_VERSION,
        next,
        NEXT_MODE_S,
        // No options, and hart 0 boots.
        0,
        0,
    ] {
        words.push(value as u32);
        words.push((value >> 32) as u32);
    }
    words
}

/// The ROM as bytes.
pub fn bytes(dtb: u64, entry: u64, next: u64) -> Vec<u8> {
    words(dtb, entry, next)
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect()
}
