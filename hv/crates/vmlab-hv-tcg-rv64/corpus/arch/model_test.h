/* SPDX-License-Identifier: MIT */
/* The model macros of riscv-arch-test (L7) for card C1. The assertion
 * macro is empty: the generated tests of the B group carry placeholder
 * values in it, and the test's check is the per-instruction lockstep
 * against the Sail model, which is the model the suite's references come
 * from. A test ends by writing 1 to `tohost`. */
#ifndef VMLAB_C1_MODEL_TEST_H
#define VMLAB_C1_MODEL_TEST_H
#define RVMODEL_BOOT
#define RVMODEL_HALT \
    la t0, tohost; li t1, 1; sd t1, 0(t0); 991: j 991b
#define RVMODEL_IO_ASSERT_GPR_EQ(scratch, actual, expected)
#define RVMODEL_DATA_BEGIN \
    .pushsection .tohost,"aw",@progbits; .balign 8; \
    .global tohost; tohost: .dword 0; .popsection; \
    .balign 16; .global begin_signature; begin_signature:
#define RVMODEL_DATA_END \
    .balign 16; .global end_signature; end_signature:
#endif
