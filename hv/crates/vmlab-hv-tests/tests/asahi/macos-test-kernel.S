// The test kernel of phase macos-m1 F1 (card #1699): entered by the boot
// stage for a kernel collection with the MMU off and x0 at the boot
// arguments, it prints on the first serial port the fields of the boot
// arguments, its exception level, SPRR_CONFIG_EL1 and GXF_CONFIG_EL1, and
// each entry of /chosen/memory-map of the device tree, then waits.
// Its stack is the 2 pages of zeros of the __DATA segment that follows
// its 16K __TEXT_EXEC segment (vmlab_hv_firmware::apple::testing).
_start:
    mov x19, x0                       // the boot arguments
    adr x9, _start
    add sp, x9, #0xc, lsl #12         // the top of __DATA
    movz x20, #0x3520, lsl #16
    movk x20, #0x2, lsl #32           // the serial port, 0x2_3520_0000
    adr x0, s_banner
    bl puts
    adr x0, s_revision
    ldrh w1, [x19]
    bl field
    adr x0, s_version
    ldrh w1, [x19, #2]
    bl field
    adr x0, s_virt_base
    ldr x1, [x19, #8]
    bl field
    adr x0, s_phys_base
    ldr x1, [x19, #16]
    bl field
    adr x0, s_mem_size
    ldr x1, [x19, #24]
    bl field
    adr x0, s_top
    ldr x1, [x19, #32]
    bl field
    adr x0, s_devtree
    ldr x1, [x19, #96]
    bl field
    adr x0, s_devtree_size
    ldr w1, [x19, #104]
    bl field
    adr x0, s_mem_size_actual
    ldr x1, [x19, #728]
    bl field
    adr x0, s_cmdline
    bl puts
    add x0, x19, #112
    bl puts
    bl newline
    adr x0, s_level
    mrs x1, CurrentEL
    lsr x1, x1, #2
    bl field
    adr x0, s_sprr
    mrs x1, s3_6_c15_c1_0             // SPRR_CONFIG_EL1
    bl field
    adr x0, s_gxf
    mrs x1, s3_6_c15_c1_2             // GXF_CONFIG_EL1
    bl field
    ldr x1, [x19, #96]                // the tree: devtree - virt_base + phys_base
    ldr x2, [x19, #8]
    ldr x3, [x19, #16]
    sub x0, x1, x2
    add x0, x0, x3
    adr x1, n_chosen
    bl child
    cbz x0, missing
    adr x1, n_memory_map
    bl child
    cbz x0, missing
    bl memory_map
    adr x0, s_end
    bl puts
halt:
    wfi
    b halt
missing:
    adr x0, s_missing
    bl puts
    b halt

// putc: w0 to the serial port, once UTRSTAT says the buffer is empty.
putc:
    ldr w4, [x20, #0x10]
    tbz w4, #1, putc
    str w0, [x20, #0x20]
    ret

newline:
    mov w0, #10
    b putc

// puts: the NUL-terminated string at x0.
puts:
    stp x30, x7, [sp, #-16]!
    mov x7, x0
1:  ldrb w0, [x7], #1
    cbz w0, 2f
    bl putc
    b 1b
2:  ldp x30, x7, [sp], #16
    ret

// hex: x1 as 16 hex digits.
hex:
    stp x30, x6, [sp, #-16]!
    mov x6, #60
1:  lsr x2, x1, x6
    and x2, x2, #0xf
    cmp x2, #10
    b.lo 2f
    add x2, x2, #39
2:  add w0, w2, #48
    bl putc
    subs x6, x6, #4
    b.ge 1b
    ldp x30, x6, [sp], #16
    ret

// field: the label at x0, x1 in hex, a newline.
field:
    stp x30, x8, [sp, #-16]!
    mov x8, x1
    bl puts
    mov x1, x8
    bl hex
    bl newline
    ldp x30, x8, [sp], #16
    ret

// props: x0 the node; out: x0 its first child, x1 its count of children.
props:
    ldr w2, [x0]
    ldr w1, [x0, #4]
    add x0, x0, #8
1:  cbz w2, 2f
    ldr w3, [x0, #32]
    and w3, w3, #0xfffff
    add w3, w3, #3
    and w3, w3, #0xfffffffc
    add x0, x0, #36
    add x0, x0, x3
    sub w2, w2, #1
    b 1b
2:  ret

// skip: x0 the node; out: x0 the node after it and its children.
skip:
    stp x30, x22, [sp, #-16]!
    bl props
    mov x22, x1
1:  cbz x22, 2f
    bl skip
    sub x22, x22, #1
    b 1b
2:  ldp x30, x22, [sp], #16
    ret

// child: x0 the node, x1 a name; out: x0 the child of that name, or 0.
// A node's first property is its name.
child:
    stp x30, x23, [sp, #-32]!
    stp x24, x25, [sp, #16]
    mov x24, x1
    bl props
    mov x23, x1
1:  cbz x23, 4f
    mov x25, x0
    add x2, x25, #44
    mov x3, x24
2:  ldrb w4, [x2], #1
    ldrb w5, [x3], #1
    cmp w4, w5
    b.ne 3f
    cbnz w4, 2b
    mov x0, x25
    b 5f
3:  mov x0, x25
    bl skip
    sub x23, x23, #1
    b 1b
4:  mov x0, #0
5:  ldp x24, x25, [sp, #16]
    ldp x30, x23, [sp], #32
    ret

// memory_map: x0 the node; each property but `name` as
// "memory-map <name> <address> <size>".
memory_map:
    stp x30, x26, [sp, #-32]!
    stp x27, x28, [sp, #16]
    ldr w26, [x0]
    add x27, x0, #8
1:  cbz w26, 3f
    ldr w4, [x27]
    movz w5, #0x616e
    movk w5, #0x656d, lsl #16         // "name"
    cmp w4, w5
    b.ne 2f
    ldrb w4, [x27, #4]
    cbz w4, 4f
2:  adr x0, s_entry
    bl puts
    mov x0, x27
    bl puts
    mov w0, #32
    bl putc
    ldr w1, [x27, #36]
    ldr w2, [x27, #40]
    orr x1, x1, x2, lsl #32
    bl hex
    mov w0, #32
    bl putc
    ldr w1, [x27, #44]
    ldr w2, [x27, #48]
    orr x1, x1, x2, lsl #32
    bl hex
    bl newline
4:  ldr w3, [x27, #32]
    and w3, w3, #0xfffff
    add w3, w3, #3
    and w3, w3, #0xfffffffc
    add x27, x27, #36
    add x27, x27, x3
    sub w26, w26, #1
    b 1b
3:  ldp x27, x28, [sp, #16]
    ldp x30, x26, [sp], #32
    ret

s_banner: .asciz "macos test kernel\n"
s_revision: .asciz "revision "
s_version: .asciz "version "
s_virt_base: .asciz "virt_base "
s_phys_base: .asciz "phys_base "
s_mem_size: .asciz "mem_size "
s_top: .asciz "top_of_kernel_data "
s_devtree: .asciz "devtree "
s_devtree_size: .asciz "devtree_size "
s_mem_size_actual: .asciz "mem_size_actual "
s_cmdline: .asciz "cmdline "
s_level: .asciz "level "
s_sprr: .asciz "sprr_config "
s_gxf: .asciz "gxf_config "
s_entry: .asciz "memory-map "
s_end: .asciz "macos test kernel: end\n"
s_missing: .asciz "macos test kernel: no /chosen/memory-map\n"
n_chosen: .asciz "chosen"
n_memory_map: .asciz "memory-map"
