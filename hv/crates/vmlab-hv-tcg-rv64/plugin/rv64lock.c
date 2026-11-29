/*
 * rv64lock: the QEMU TCG plugin of the window boot lockstep of riscv64
 * (phase 3b, DESIGN.md O3, card C7). It writes one binary record to `out`
 * before each instruction that hart 0 executes, one for each memory write
 * and each load that a device answers, and one for each trap.
 *
 * This file is our own code. It includes QEMU's plugin API header
 * (qemu-plugin.h, the header for third-party plugins) and reads no other
 * QEMU source (DESIGN.md X1). Its form is that of a64lock.c of phase 3d.
 *
 * Arguments:
 *   out=<path>    where the records go: a FIFO that the follower reads.
 *   regs=A:B:...  the registers of each instruction record, by the names of
 *                 the plugin API, 64 bits each, in this order.
 *   names=<path>  write the name of every register that the plugin API
 *                 offers to this file, one per line.
 *   pipe=<bytes>  ask for a FIFO of this size.
 *
 * The stream, little-endian:
 *   header        "RV64LCK1", u32 0, u32 count of regs
 *   instruction   u32 1, u32 the first 32 bits of the instruction, u64 pc,
 *                 u64 for each register of regs=
 *   memory write  u32 2, u32 size in bytes, u64 vaddr, u64 value
 *   discontinuity u32 3, u32 type (1 interrupt, 2 exception, 4 host call),
 *                 u64 from_pc, u64 to_pc
 *   device read   u32 4, u32 size in bytes, u64 physical address, u64 value
 *
 * Each record is one write(2) of less than PIPE_BUF bytes.
 */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <glib.h>
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <qemu-plugin.h>

QEMU_PLUGIN_EXPORT int qemu_plugin_version = QEMU_PLUGIN_VERSION;

enum { REC_INSN = 1, REC_MEM = 2, REC_DISCON = 3, REC_READ = 4 };
enum { MAX_REGS = 128 };

static int out_fd = -1;
static int pipe_bytes;
static char *reg_name[MAX_REGS];
static struct qemu_plugin_register *reg_handle[MAX_REGS];
static int reg_count;
static struct qemu_plugin_register *reg_pc;
static const char *names_path;
static GByteArray *scratch;
static int ready;
static uint64_t tb_base;

static void emit(const void *data, size_t len)
{
    const uint8_t *p = data;
    while (len) {
        ssize_t n = write(out_fd, p, len);
        if (n < 0) {
            if (errno == EINTR) {
                continue;
            }
            /* The follower went away. */
            _exit(0);
        }
        p += n;
        len -= n;
    }
}

static uint64_t read_reg(struct qemu_plugin_register *reg)
{
    uint64_t value = 0;
    g_byte_array_set_size(scratch, 0);
    if (reg && qemu_plugin_read_register(reg, scratch)) {
        memcpy(&value, scratch->data, MIN(scratch->len, 8));
    }
    return value;
}

static void insn_exec(unsigned int vcpu, void *udata)
{
    static uint64_t rec[2 + MAX_REGS];
    uint64_t packed = (uint64_t)(uintptr_t)udata;
    uint32_t head[2] = { REC_INSN, (uint32_t)packed };
    if (!ready || vcpu != 0) {
        return;
    }
    memcpy(&rec[0], head, 8);
    rec[1] = tb_base + (packed >> 32);
    for (int i = 0; i < reg_count; i++) {
        rec[2 + i] = read_reg(reg_handle[i]);
    }
    emit(rec, 8 * (2 + reg_count));
}

static void mem_access(unsigned int vcpu, qemu_plugin_meminfo_t info, uint64_t vaddr, void *udata)
{
    struct {
        uint32_t tag, size;
        uint64_t address, value;
    } rec = { REC_MEM, 1u << qemu_plugin_mem_size_shift(info), vaddr, 0 };
    qemu_plugin_mem_value value = qemu_plugin_mem_get_value(info);
    if (!ready || vcpu != 0) {
        return;
    }
    if (!qemu_plugin_mem_is_store(info)) {
        struct qemu_plugin_hwaddr *hw = qemu_plugin_get_hwaddr(info, vaddr);
        if (!hw || !qemu_plugin_hwaddr_is_io(hw)) {
            return;
        }
        rec.tag = REC_READ;
        rec.address = qemu_plugin_hwaddr_phys_addr(hw);
    }
    switch (value.type) {
    case QEMU_PLUGIN_MEM_VALUE_U8:
        rec.value = value.data.u8;
        break;
    case QEMU_PLUGIN_MEM_VALUE_U16:
        rec.value = value.data.u16;
        break;
    case QEMU_PLUGIN_MEM_VALUE_U32:
        rec.value = value.data.u32;
        break;
    case QEMU_PLUGIN_MEM_VALUE_U64:
        rec.value = value.data.u64;
        break;
    case QEMU_PLUGIN_MEM_VALUE_U128:
        rec.value = value.data.u128.low;
        break;
    }
    emit(&rec, sizeof(rec));
}

static void discon(unsigned int vcpu, enum qemu_plugin_discon_type type,
                   uint64_t from_pc, uint64_t to_pc, void *udata)
{
    struct {
        uint32_t tag, type;
        uint64_t from_pc, to_pc;
    } rec = { REC_DISCON, (uint32_t)type, from_pc, to_pc };
    if (!ready || vcpu != 0) {
        return;
    }
    emit(&rec, sizeof(rec));
}

static void tb_exec(unsigned int vcpu, void *udata)
{
    uint64_t pc;
    if (vcpu != 0) {
        return;
    }
    tb_base = (uint64_t)(uintptr_t)udata;
    /* A block can run at another virtual address than the one that it was
     * translated at: the PC register says where. */
    if (ready && reg_pc) {
        pc = read_reg(reg_pc);
        if (scratch->len >= 8) {
            tb_base = pc;
        }
    }
}

static void tb_trans(struct qemu_plugin_tb *tb, void *udata)
{
    size_t n = qemu_plugin_tb_n_insns(tb);
    uint64_t base = qemu_plugin_tb_vaddr(tb);
    qemu_plugin_register_vcpu_tb_exec_cb(tb, tb_exec, QEMU_PLUGIN_CB_R_REGS,
                                         (void *)(uintptr_t)base);
    for (size_t i = 0; i < n; i++) {
        struct qemu_plugin_insn *insn = qemu_plugin_tb_get_insn(tb, i);
        uint32_t encoding = 0;
        uint64_t offset = qemu_plugin_insn_vaddr(insn) - base;
        qemu_plugin_insn_data(insn, &encoding, MIN(sizeof(encoding), qemu_plugin_insn_size(insn)));
        qemu_plugin_register_vcpu_insn_exec_cb(insn, insn_exec, QEMU_PLUGIN_CB_R_REGS,
                                               (void *)(uintptr_t)(encoding | offset << 32));
        qemu_plugin_register_vcpu_mem_cb(insn, mem_access, QEMU_PLUGIN_CB_NO_REGS,
                                         QEMU_PLUGIN_MEM_RW, NULL);
    }
}

static void vcpu_init(unsigned int vcpu, void *udata)
{
    GArray *regs;
    int missing = 0;
    if (vcpu != 0 || ready) {
        return;
    }
    regs = qemu_plugin_get_registers();
    if (names_path) {
        FILE *names = fopen(names_path, "w");
        if (!names) {
            fprintf(stderr, "rv64lock: open %s: %s\n", names_path, strerror(errno));
            exit(1);
        }
        for (guint i = 0; regs && i < regs->len; i++) {
            qemu_plugin_reg_descriptor *r = &g_array_index(regs, qemu_plugin_reg_descriptor, i);
            fprintf(names, "%s %s\n", r->name, r->feature ? r->feature : "-");
        }
        fclose(names);
    }
    for (guint i = 0; regs && i < regs->len; i++) {
        qemu_plugin_reg_descriptor *r = &g_array_index(regs, qemu_plugin_reg_descriptor, i);
        if (!strcmp(r->name, "pc")) {
            reg_pc = r->handle;
        }
        for (int k = 0; k < reg_count; k++) {
            if (!reg_handle[k] && !strcmp(r->name, reg_name[k])) {
                reg_handle[k] = r->handle;
            }
        }
    }
    for (int k = 0; k < reg_count; k++) {
        if (!reg_handle[k]) {
            fprintf(stderr, "rv64lock: the plugin API offers no register %s\n", reg_name[k]);
            missing++;
        }
    }
    if (missing || !reg_pc) {
        fprintf(stderr, "rv64lock: %d registers are missing\n", missing + !reg_pc);
        exit(1);
    }
    ready = 1;
}

QEMU_PLUGIN_EXPORT int qemu_plugin_install(qemu_plugin_id_t id, const qemu_info_t *info,
                                           int argc, char **argv)
{
    const char *path = NULL;
    struct {
        char magic[8];
        uint32_t flags, count;
    } header = { { 'R', 'V', '6', '4', 'L', 'C', 'K', '1' }, 0, 0 };
    for (int i = 0; i < argc; i++) {
        if (g_str_has_prefix(argv[i], "out=")) {
            path = argv[i] + 4;
        } else if (g_str_has_prefix(argv[i], "pipe=")) {
            pipe_bytes = atoi(argv[i] + 5);
        } else if (g_str_has_prefix(argv[i], "names=")) {
            names_path = argv[i] + 6;
        } else if (g_str_has_prefix(argv[i], "regs=")) {
            char **parts = g_strsplit(argv[i] + 5, ":", -1);
            for (int k = 0; parts[k]; k++) {
                if (reg_count == MAX_REGS) {
                    fprintf(stderr, "rv64lock: more than %d regs\n", MAX_REGS);
                    return -1;
                }
                reg_name[reg_count++] = parts[k];
            }
        } else {
            fprintf(stderr, "rv64lock: unknown argument %s\n", argv[i]);
            return -1;
        }
    }
    if (!path) {
        fprintf(stderr, "rv64lock: give out=<path>\n");
        return -1;
    }
    out_fd = open(path, O_WRONLY);
    if (out_fd < 0) {
        fprintf(stderr, "rv64lock: open %s: %s\n", path, strerror(errno));
        return -1;
    }
    if (pipe_bytes > 0 && fcntl(out_fd, F_SETPIPE_SZ, pipe_bytes) < 0) {
        fprintf(stderr, "rv64lock: FIFO of %d bytes: %s\n", pipe_bytes, strerror(errno));
    }
    scratch = g_byte_array_new();
    header.count = reg_count;
    emit(&header, sizeof(header));
    qemu_plugin_register_vcpu_init_cb(id, vcpu_init, NULL);
    qemu_plugin_register_vcpu_tb_trans_cb(id, tb_trans, NULL);
    qemu_plugin_register_vcpu_discon_cb(id, QEMU_PLUGIN_DISCON_ALL, discon, NULL);
    return 0;
}
