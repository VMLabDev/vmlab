/* SPDX-License-Identifier: MIT */
/* The test environment of card C1 for riscv-tests (L6): no CSR, no trap
 * vector, no privilege change, no ecall. The core of C1 runs in M-mode from
 * the reset. A test ends by writing `tohost`: 1 for a pass, and
 * (n << 1) | 1 for a failure of test n, the codes of the `p` environment of
 * riscv-tests, and then jumps to itself. The F and D tests (card C3) run
 * with FS on from the start of the lockstep: their `init` does not write
 * `mstatus`, a CSR of card C4. */
#ifndef VMLAB_C1_RISCV_TEST_H
#define VMLAB_C1_RISCV_TEST_H

#define RVTEST_RV64U .macro init; .endm
#define RVTEST_RV32U .macro init; .endm
#define RVTEST_RV64UF .macro init; .endm
#define RVTEST_RV32UF .macro init; .endm
#define TESTNUM gp

#define RVTEST_CODE_BEGIN \
    .section .text.init; .align 6; .globl _start; _start: \
    li TESTNUM, 0; init;

#define RVTEST_CODE_END unimp

#define RVTEST_PASS \
    fence; li TESTNUM, 1; la t5, tohost; sd TESTNUM, 0(t5); 2: j 2b

#define RVTEST_FAIL \
    fence; 1: beqz TESTNUM, 1b; sll TESTNUM, TESTNUM, 1; \
    or TESTNUM, TESTNUM, 1; la t5, tohost; sd TESTNUM, 0(t5); 2: j 2b

#define EXTRA_DATA

#define RVTEST_DATA_BEGIN \
    EXTRA_DATA \
    .pushsection .tohost,"aw",@progbits; .align 6; .global tohost; tohost: .dword 0; \
    .size tohost, 8; .align 6; .global fromhost; fromhost: .dword 0; .size fromhost, 8; \
    .popsection; .align 4; .global begin_signature; begin_signature:

#define RVTEST_DATA_END .align 4; .global end_signature; end_signature:

#endif
