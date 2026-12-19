// The test kernel of phase macos-m1 F1 (card #1699): entered by the boot
// stage for a kernel collection with the MMU off and x0 at the boot
// arguments, it prints on the first serial port the fields of the boot
// arguments, its exception level, SPRR_CONFIG_EL1 and GXF_CONFIG_EL1, and
// each entry of /chosen/memory-map of the device tree. Then (card #1704,
// MC4) each property of /chosen, /cpus/cpu0, /cpus/cpu1 and /defaults as
// "<node> <name> <size> <first 8 bytes>", reads 0x2_9000_0000, where the
// made-up tree of the test names a node and the machine has no device
// (HM2), then (card #2765, GPU YC2) each property of /arm-io/sgx and
// /arm-io/gfx-asc as "sgx ..." and "gfx-asc ...", where the tree has
// them, then (card #2684, V3p) each property of /chosen/lock-regs/amcc
// and its child amcc-ctrr-a as "amcc ..." and "amcc-ctrr-a ...", and
// drives the memory controller's lock block in plane 1 at
// 0x2_0000_0000 + 0x40000: it writes the lower and upper limits, the
// enable and the lock, writes the lower limit and the cache status again,
// and prints what the lower limit, the lock and the cache status read as
// "amcc_lower", "amcc_lock" and "amcc_cache". Then (card #2723, Q14 = O1)
// it drives the mailbox of the SEP's block at 0x2_4240_0000 + 0x8000 as
// the kernel of macOS does, in words of 32 bits: it sets bit 0 of the A2I
// control, sends the boot ROM (endpoint 0xff) a request of type 0x1b,
// prints the two controls as "sep_a2i" and "sep_i2a" and the low word of
// the reply as "sep_reply", reads the reply's other three words, sends a
// request of type 2, and prints the I2A control as "sep_silent" (the SEP
// model answers the type since card #2814; the label is from before). It
// prints its end. When
// /chosen has `vmlab-p2-probe` it then
// reads S3_7_C15_C3_0, an Apple encoding with no row, for the stop mode
// of P2. Then it waits.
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
    // The command line where the published kernel's structure has it:
    // right after the 32-bit length of the tree at +104 (card MC6y).
    add x0, x19, #108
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
    // The filled properties (card MC4).
    mov x21, #0
    bl tree_root
    adr x1, n_chosen
    bl child
    cbz x0, 1f
    mov x21, x0                       // /chosen, for the probe
    adr x1, n_chosen
    bl dump
1:  bl tree_root
    adr x1, n_cpus
    bl child
    cbz x0, 3f
    mov x28, x0
    adr x1, n_cpu0
    bl child
    cbz x0, 2f
    adr x1, n_cpu0
    bl dump
2:  mov x0, x28
    adr x1, n_cpu1
    bl child
    cbz x0, 3f
    adr x1, n_cpu1
    bl dump
3:  bl tree_root
    adr x1, n_defaults
    bl child
    cbz x0, 4f
    adr x1, n_defaults
    bl dump
4:  movz x9, #0x9000, lsl #16
    movk x9, #0x2, lsl #32            // HM2: no device at 0x2_9000_0000
    ldr w10, [x9]
    // GPU YC2 (card #2765, V3w and V3x): the GPU's two nodes.
    bl tree_root
    adr x1, n_arm_io
    bl child
    cbz x0, 8f
    mov x28, x0
    adr x1, n_sgx
    bl child
    cbz x0, 7f
    adr x1, n_sgx
    bl dump
7:  mov x0, x28
    adr x1, n_gfx_asc
    bl child
    cbz x0, 8f
    adr x1, n_gfx_asc
    bl dump
8:
    // V3p (card #2684): the lock-regs nodes, then the lock block.
    bl tree_root
    adr x1, n_chosen
    bl child
    cbz x0, 6f
    adr x1, n_lock_regs
    bl child
    cbz x0, 6f
    adr x1, n_amcc
    bl child
    cbz x0, 6f
    mov x28, x0
    adr x1, n_amcc
    bl dump
    mov x0, x28
    adr x1, n_ctrr_a
    bl child
    cbz x0, 6f
    adr x1, n_ctrr_a
    bl dump
6:  movz x9, #0x2, lsl #32
    add x9, x9, #0x40, lsl #12        // plane 1 of the aperture
    mov w10, #0x111
    str w10, [x9, #0x680]             // lower limit
    mov w10, #0x222
    str w10, [x9, #0x684]             // upper limit
    mov w10, #1
    str w10, [x9, #0x688]             // enable
    str w10, [x9, #0x68c]             // lock
    mov w10, #0x333
    str w10, [x9, #0x680]             // dropped: the plane is locked
    mov w10, #0x1f
    str w10, [x9, #0x1c00]            // kept under the mask: the cache enable
    adr x0, s_amcc_lower
    ldr w1, [x9, #0x680]
    bl field
    adr x0, s_amcc_lock
    ldr w1, [x9, #0x68c]
    bl field
    adr x0, s_amcc_cache
    ldr w1, [x9, #0x1c00]
    bl field
    movz x9, #0x4240, lsl #16
    movk x9, #0x2, lsl #32
    add x9, x9, #0x8, lsl #12         // the mailbox of the SEP's block
    ldr w10, [x9, #0x110]             // the A2I control
    orr w10, w10, #1
    str w10, [x9, #0x110]
    movz w10, #0xff                   // endpoint 0xff, tag 0
    movk w10, #0x1b, lsl #16          // type 0x1b, parameter 0
    str w10, [x9, #0x800]
    str wzr, [x9, #0x804]
    str wzr, [x9, #0x808]
    str wzr, [x9, #0x80c]             // the SEP takes it here
    adr x0, s_sep_a2i
    ldr w1, [x9, #0x110]
    bl field
    adr x0, s_sep_i2a
    ldr w1, [x9, #0x114]
    bl field
    adr x0, s_sep_reply
    ldr w1, [x9, #0x830]
    bl field
    ldr w10, [x9, #0x834]
    ldr w10, [x9, #0x838]
    ldr w10, [x9, #0x83c]             // the reply leaves I2A here
    movz w10, #0xff
    movk w10, #0x2, lsl #16           // type 2: get status (answered since #2814)
    str w10, [x9, #0x800]
    str wzr, [x9, #0x804]
    str wzr, [x9, #0x808]
    str wzr, [x9, #0x80c]
    adr x0, s_sep_silent
    ldr w1, [x9, #0x114]
    bl field
    adr x0, s_end
    bl puts
    cbz x21, halt
    mov x0, x21
    adr x1, n_probe
    bl prop
    cbz x0, halt
    adr x0, s_probe
    bl puts
    mrs x1, s3_7_c15_c3_0             // P2: an Apple encoding with no row
    adr x0, s_went_on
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

// tree_root: x0 the root of the tree, devtree - virt_base + phys_base.
tree_root:
    ldr x1, [x19, #96]
    ldr x2, [x19, #8]
    ldr x3, [x19, #16]
    sub x0, x1, x2
    add x0, x0, x3
    ret

// dump: x0 the node, x1 a label; each property but `name` as
// "<label> <name> <size> <first 8 bytes>".
dump:
    stp x30, x26, [sp, #-32]!
    stp x27, x28, [sp, #16]
    mov x28, x1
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
2:  mov x0, x28
    bl puts
    mov w0, #32
    bl putc
    mov x0, x27
    bl puts
    mov w0, #32
    bl putc
    ldr w1, [x27, #32]
    and w1, w1, #0x7fffffff
    bl hex
    mov w0, #32
    bl putc
    ldr w1, [x27, #36]
    ldr w2, [x27, #40]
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

// prop: x0 the node, x1 a name; out: x0 the property of that name, or 0.
prop:
    stp x30, x26, [sp, #-32]!
    stp x27, x28, [sp, #16]
    mov x28, x1
    ldr w26, [x0]
    add x27, x0, #8
1:  cbz w26, 4f
    mov x2, x27
    mov x3, x28
2:  ldrb w4, [x2], #1
    ldrb w5, [x3], #1
    cmp w4, w5
    b.ne 3f
    cbnz w4, 2b
    mov x0, x27
    b 5f
3:  ldr w3, [x27, #32]
    and w3, w3, #0xfffff
    add w3, w3, #3
    and w3, w3, #0xfffffffc
    add x27, x27, #36
    add x27, x27, x3
    sub w26, w26, #1
    b 1b
4:  mov x0, #0
5:  ldp x27, x28, [sp, #16]
    ldp x30, x26, [sp], #32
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
n_cpus: .asciz "cpus"
n_cpu0: .asciz "cpu0"
n_cpu1: .asciz "cpu1"
n_defaults: .asciz "defaults"
n_probe: .asciz "vmlab-p2-probe"
n_lock_regs: .asciz "lock-regs"
n_amcc: .asciz "amcc"
n_ctrr_a: .asciz "amcc-ctrr-a"
n_arm_io: .asciz "arm-io"
n_sgx: .asciz "sgx"
n_gfx_asc: .asciz "gfx-asc"
s_amcc_lower: .asciz "amcc_lower "
s_amcc_lock: .asciz "amcc_lock "
s_amcc_cache: .asciz "amcc_cache "
s_sep_a2i: .asciz "sep_a2i "
s_sep_i2a: .asciz "sep_i2a "
s_sep_reply: .asciz "sep_reply "
s_sep_silent: .asciz "sep_silent "
s_probe: .asciz "macos test kernel: p2 probe\n"
s_went_on: .asciz "macos test kernel: p2 went on\n"
