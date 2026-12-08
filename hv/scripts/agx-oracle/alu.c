/*
 * The generated corpus of GD5 for asahi GZ8 (hv/docs/plans/phase-asahi/
 * GS1-GPU.md): fragment programs of arithmetic and of control flow, built
 * here as NIR and compiled by Mesa's own AGX compiler, the way the GL driver
 * compiles a fragment shader whose output is one render target.
 *
 * This file is ours. It links against the static libraries of a Mesa build
 * at the pin of GW2 (mesa-26.3.1) and calls Mesa's functions; it copies none
 * of Mesa's code. It runs under Mesa's asahi drm-shim, so no GPU and no
 * device node of the host is opened.
 *
 * Every program reads four 32-bit uniforms (halves 4 to 11, reserved for it
 * as the GL driver reserves the clear colour) and the pixel, forms its
 * sources from them so that no source is uniform:
 *
 *    s0 = u0 + x, s1 = u1 + y, s2 = u2 + x + y, s3 = u3
 *
 * (a fourth source of an operation, as the width of bitfield_insert, is s3)
 * and writes one 32-bit result into component x of render target 0, an
 * r32g32b32a32_uint target (components y, z and w are 0). A 16-bit source
 * is the low half of its 32-bit one, and a 16-bit or boolean result is
 * zero-extended. The harness of the translator (tests/alu.rs) knows what
 * each named program means and checks the translation computes it.
 *
 * Each program is compiled in a child process, so a NIR operation that the
 * backend does not take (an assertion of Mesa's) is reported on stderr and
 * the corpus goes on.
 */

#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

#include "asahi/compiler/agx_compile.h"
#include "asahi/compiler/agx_nir.h"
#include "asahi/isa/disasm.h"
#include "asahi/lib/agx_tilebuffer.h"
#include "compiler/glsl_types.h"
#include "compiler/nir/nir.h"
#include "compiler/nir/nir_builder.h"
#include "compiler/nir/nir_control_flow.h"
#include "util/format/u_format.h"

static void
json_string(FILE *fp, const char *s)
{
   fputc('"', fp);
   for (; *s; ++s) {
      if (*s == '"' || *s == '\\')
         fprintf(fp, "\\%c", *s);
      else if (*s == '\n')
         fprintf(fp, "\\n");
      else if (*s == '\t')
         fprintf(fp, "\\t");
      else if ((unsigned char)*s < 0x20)
         fprintf(fp, "\\u%04x", *s);
      else
         fputc(*s, fp);
   }
   fputc('"', fp);
}

static void
disasm(FILE *out, const char *label, const uint8_t *code, size_t len)
{
   char *text = NULL;
   size_t size = 0;
   FILE *fp = open_memstream(&text, &size);
   bool errors = agx2_disassemble((uint8_t *)code, len, fp);
   fclose(fp);
   fprintf(out, "\"%s_errors\":%s,\"%s\":", label, errors ? "true" : "false",
           label);
   json_string(out, text ? text : "");
   free(text);
}

struct ctx {
   nir_builder *b;
   nir_def *s32[4];
};

static nir_def *
src(struct ctx *c, unsigned i, unsigned bits)
{
   nir_def *v = c->s32[i];
   return bits == 16 ? nir_u2u16(c->b, v) : v;
}

/* --- the arithmetic programs: one NIR operation on s0, s1, s2 --- */

static nir_op
find_op(const char *name)
{
   for (unsigned i = 0; i < nir_num_opcodes; ++i) {
      if (nir_op_infos[i].name && !strcmp(nir_op_infos[i].name, name))
         return i;
   }
   fprintf(stderr, "no NIR operation %s\n", name);
   exit(2);
}

static nir_def *
widen(nir_builder *b, nir_def *r)
{
   if (r->bit_size == 1)
      return nir_b2i32(b, r);
   if (r->bit_size == 16)
      return nir_u2u32(b, r);
   return r;
}

static nir_def *
build_alu(struct ctx *c, const char *name, unsigned bits)
{
   nir_builder *b = c->b;
   if (!strcmp(name, "bcsel")) {
      nir_def *cond = nir_ult(b, c->s32[0], c->s32[1]);
      return nir_bcsel(b, cond, src(c, 1, bits), src(c, 2, bits));
   }
   nir_op op = find_op(name);
   const nir_op_info *info = &nir_op_infos[op];
   nir_def *s[4] = {NULL, NULL, NULL, NULL};
   for (unsigned i = 0; i < info->num_inputs; ++i) {
      unsigned size = nir_alu_type_get_type_size(info->input_types[i]);
      if (size == 1)
         s[i] = nir_ult(b, c->s32[i], c->s32[(i + 1) % 4]);
      else
         s[i] = src(c, i, size ? size : bits);
   }
   return nir_build_alu(b, op, s[0], s[1], s[2], s[3]);
}

/* --- the control flow programs --- */

static nir_variable *
local(nir_builder *b, const char *name)
{
   return nir_local_variable_create(b->impl, glsl_uint_type(), name);
}

static nir_def *
build_cf(struct ctx *c, const char *name)
{
   nir_builder *b = c->b;
   nir_def *a = c->s32[0], *bb = c->s32[1], *cc = c->s32[2];
   nir_variable *r = local(b, "r");
   nir_variable *i = local(b, "i");

   if (!strcmp(name, "if_else")) {
      /* r = a < b ? a + 1 : b * 3 */
      nir_push_if(b, nir_ult(b, a, bb));
      nir_store_var(b, r, nir_iadd_imm(b, a, 1), 1);
      nir_push_else(b, NULL);
      nir_store_var(b, r, nir_imul_imm(b, bb, 3), 1);
      nir_pop_if(b, NULL);
   } else if (!strcmp(name, "if_only")) {
      /* r = a; if (a & 1) r ^= b */
      nir_store_var(b, r, a, 1);
      nir_push_if(b, nir_i2b(b, nir_iand_imm(b, a, 1)));
      nir_store_var(b, r, nir_ixor(b, nir_load_var(b, r), bb), 1);
      nir_pop_if(b, NULL);
   } else if (!strcmp(name, "if_nested")) {
      /* if (a & 1) { if (b & 2) r = a + b; else r = a - b; } else r = c */
      nir_push_if(b, nir_i2b(b, nir_iand_imm(b, a, 1)));
      nir_push_if(b, nir_i2b(b, nir_iand_imm(b, bb, 2)));
      nir_store_var(b, r, nir_iadd(b, a, bb), 1);
      nir_push_else(b, NULL);
      nir_store_var(b, r, nir_isub(b, a, bb), 1);
      nir_pop_if(b, NULL);
      nir_push_else(b, NULL);
      nir_store_var(b, r, cc, 1);
      nir_pop_if(b, NULL);
   } else if (!strcmp(name, "if_float")) {
      /* r = float(a) < float(b) * 0.5 ? a : b, through a float compare */
      nir_def *fa = nir_u2f32(b, nir_iand_imm(b, a, 0xffff));
      nir_def *fb = nir_fmul_imm(b, nir_u2f32(b, nir_iand_imm(b, bb, 0xffff)),
                                 0.5);
      nir_push_if(b, nir_flt(b, fa, fb));
      nir_store_var(b, r, a, 1);
      nir_push_else(b, NULL);
      nir_store_var(b, r, nir_ixor(b, bb, cc), 1);
      nir_pop_if(b, NULL);
   } else if (!strcmp(name, "loop_count")) {
      /* r = 0; for (i = 0; i < (a & 7); i++) r += b ^ i */
      nir_store_var(b, r, nir_imm_int(b, 0), 1);
      nir_store_var(b, i, nir_imm_int(b, 0), 1);
      nir_push_loop(b);
      {
         nir_def *iv = nir_load_var(b, i);
         nir_break_if(b, nir_uge(b, iv, nir_iand_imm(b, a, 7)));
         nir_store_var(b, r,
                       nir_iadd(b, nir_load_var(b, r), nir_ixor(b, bb, iv)), 1);
         nir_store_var(b, i, nir_iadd_imm(b, iv, 1), 1);
      }
      nir_pop_loop(b, NULL);
   } else if (!strcmp(name, "loop_continue")) {
      /* r = c; for (i = 0; i < (a & 15); i++) { if (i & 1) continue; r += i * b } */
      nir_store_var(b, r, cc, 1);
      nir_store_var(b, i, nir_imm_int(b, 0), 1);
      /* A continue needs a continue construct, which is lowered below, as
       * the GL frontend's loops are.
       */
      nir_loop *loop = nir_push_loop(b);
      nir_loop_add_continue_construct(loop);
      {
         nir_def *iv = nir_load_var(b, i);
         nir_break_if(b, nir_uge(b, iv, nir_iand_imm(b, a, 15)));
         nir_store_var(b, i, nir_iadd_imm(b, iv, 1), 1);
         nir_push_if(b, nir_i2b(b, nir_iand_imm(b, iv, 1)));
         nir_jump(b, nir_jump_continue);
         nir_pop_if(b, NULL);
         nir_store_var(b, r,
                       nir_iadd(b, nir_load_var(b, r), nir_imul(b, iv, bb)), 1);
      }
      nir_pop_loop(b, NULL);
   } else if (!strcmp(name, "loop_nested")) {
      /* r = 0; for (i < (a & 3)) for (j < (b & 3)) r = r * 3 + i + 2 * j + c */
      nir_variable *j = local(b, "j");
      nir_store_var(b, r, nir_imm_int(b, 0), 1);
      nir_store_var(b, i, nir_imm_int(b, 0), 1);
      nir_push_loop(b);
      {
         nir_def *iv = nir_load_var(b, i);
         nir_break_if(b, nir_uge(b, iv, nir_iand_imm(b, a, 3)));
         nir_store_var(b, j, nir_imm_int(b, 0), 1);
         nir_push_loop(b);
         {
            nir_def *jv = nir_load_var(b, j);
            nir_break_if(b, nir_uge(b, jv, nir_iand_imm(b, bb, 3)));
            nir_def *t = nir_iadd(b, nir_imul_imm(b, nir_load_var(b, r), 3),
                                  nir_iadd(b, iv, nir_imul_imm(b, jv, 2)));
            nir_store_var(b, r, nir_iadd(b, t, cc), 1);
            nir_store_var(b, j, nir_iadd_imm(b, jv, 1), 1);
         }
         nir_pop_loop(b, NULL);
         nir_store_var(b, i, nir_iadd_imm(b, iv, 1), 1);
      }
      nir_pop_loop(b, NULL);
   } else if (!strcmp(name, "loop_in_if")) {
      /* r = a; if (b & 1) { while (r > 100) r = r >> 1 ^ c & 0xff } */
      nir_store_var(b, r, nir_iand_imm(b, a, 0xffff), 1);
      nir_push_if(b, nir_i2b(b, nir_iand_imm(b, bb, 1)));
      nir_push_loop(b);
      {
         nir_def *rv = nir_load_var(b, r);
         nir_break_if(b, nir_ule_imm(b, rv, 100));
         nir_store_var(
            b, r,
            nir_ixor(b, nir_ushr_imm(b, rv, 1), nir_iand_imm(b, cc, 0xf)), 1);
      }
      nir_pop_loop(b, NULL);
      nir_pop_if(b, NULL);
   } else if (!strcmp(name, "loop_break_nested")) {
      /* r = 0; for (i = 0; i < 16; i++) { if (i >= (a & 15)) { if (b & 1) break; r += 100 } r += i } */
      nir_store_var(b, r, nir_imm_int(b, 0), 1);
      nir_store_var(b, i, nir_imm_int(b, 0), 1);
      nir_push_loop(b);
      {
         nir_def *iv = nir_load_var(b, i);
         nir_break_if(b, nir_uge_imm(b, iv, 16));
         nir_push_if(b, nir_uge(b, iv, nir_iand_imm(b, a, 15)));
         {
            nir_push_if(b, nir_i2b(b, nir_iand_imm(b, bb, 1)));
            nir_jump(b, nir_jump_break);
            nir_pop_if(b, NULL);
            nir_store_var(b, r, nir_iadd_imm(b, nir_load_var(b, r), 100), 1);
         }
         nir_pop_if(b, NULL);
         nir_store_var(b, r, nir_iadd(b, nir_load_var(b, r), iv), 1);
         nir_store_var(b, i, nir_iadd_imm(b, iv, 1), 1);
      }
      nir_pop_loop(b, NULL);
   } else {
      fprintf(stderr, "no control flow program %s\n", name);
      exit(2);
   }
   return nir_load_var(b, r);
}

/* --- compile and print --- */

static void
compile(FILE *out, const char *kind, const char *name, unsigned bits)
{
   nir_builder b = nir_builder_init_simple_shader(MESA_SHADER_FRAGMENT,
                                                  &agx_nir_options, "gz8");
   b.shader->info.fs.untyped_color_outputs = true;

   struct ctx c = {.b = &b};
   nir_def *px = nir_u2u32(&b, nir_load_pixel_coord(&b));
   nir_def *x = nir_channel(&b, px, 0), *y = nir_channel(&b, px, 1);
   nir_def *u[4];
   for (unsigned i = 0; i < 4; ++i)
      u[i] = nir_load_preamble(&b, 1, 32, .base = 4 + 2 * i);
   c.s32[0] = nir_iadd(&b, u[0], x);
   c.s32[1] = nir_iadd(&b, u[1], y);
   c.s32[2] = nir_iadd(&b, nir_iadd(&b, u[2], x), y);
   c.s32[3] = u[3];

   nir_def *r = !strcmp(kind, "cf") ? build_cf(&c, name)
                                    : widen(&b, build_alu(&c, name, bits));
   nir_def *zero = nir_imm_int(&b, 0);
   nir_store_output(&b, nir_vec4(&b, r, zero, zero, zero), nir_imm_int(&b, 0),
                    .write_mask = 0xf, .src_type = nir_type_uint32,
                    .io_semantics.location = FRAG_RESULT_DATA0,
                    .io_semantics.num_slots = 1);
   b.shader->info.outputs_written |= BITFIELD64_BIT(FRAG_RESULT_DATA0);

   enum pipe_format format = PIPE_FORMAT_R32G32B32A32_UINT;
   struct agx_tilebuffer_layout tib =
      agx_build_tilebuffer_layout(&format, 1, 1, false);
   struct agx_shader_key key = {
      .fs.ignore_tib_dependencies = true,
      .reserved_preamble = 12,
   };

   nir_shader *s = b.shader;
   NIR_PASS(_, s, nir_lower_continue_constructs);
   agx_preprocess_nir(s);
   unsigned bindless_base = 0;
   NIR_PASS(_, s, agx_nir_lower_tilebuffer, &tib, NULL, &bindless_base, NULL,
            NULL);

   struct agx_shader_part bin;
   agx_compile_shader_nir(s, &key, &bin);
   const uint8_t *code = bin.binary;
   unsigned size = bin.info.binary_size;

   fprintf(out, "{\"kind\":\"%s\",\"name\":\"%s\",\"bits\":%u,", kind, name,
           bits);
   fprintf(out,
           "\"reserved_preamble\":12,\"tib_offset\":%u,\"push_count\":%u,"
           "\"nr_gprs\":%u,\"has_preamble\":%s,\"preamble_offset\":%u,"
           "\"main_offset\":%u,\"binary_size\":%u,\"rodata_size\":%u,",
           agx_tilebuffer_offset_B(&tib, 0), bin.info.push_count,
           bin.info.nr_gprs, bin.info.has_preamble ? "true" : "false",
           bin.info.preamble_offset, bin.info.main_offset, size,
           bin.info.rodata.size_16);
   fprintf(out, "\"code\":\"");
   for (unsigned i = 0; i < size; ++i)
      fprintf(out, "%02x", code[i]);
   fprintf(out, "\",");
   if (bin.info.has_preamble) {
      unsigned end = bin.info.preamble_offset > bin.info.main_offset
                        ? size
                        : bin.info.main_offset;
      disasm(out, "preamble_disasm", code + bin.info.preamble_offset,
             end - bin.info.preamble_offset);
      fprintf(out, ",");
   }
   unsigned main_end = bin.info.has_preamble &&
                             bin.info.preamble_offset > bin.info.main_offset
                          ? bin.info.preamble_offset
                          : size;
   disasm(out, "main_disasm", code + bin.info.main_offset,
          main_end - bin.info.main_offset);
   fprintf(out, "}\n");
   free(bin.binary);
   ralloc_free(s);
}

/* One program in a child: its line, or nothing and a note on stderr. */
static unsigned ok, refused;

static void
run(const char *kind, const char *name, unsigned bits)
{
   fflush(stdout);
   char *text = NULL;
   size_t len = 0;
   int fds[2];
   if (pipe(fds))
      exit(1);
   pid_t pid = fork();
   if (pid == 0) {
      close(fds[0]);
      FILE *fp = fdopen(fds[1], "w");
      compile(fp, kind, name, bits);
      fclose(fp);
      _exit(0);
   }
   close(fds[1]);
   FILE *in = fdopen(fds[0], "r");
   FILE *buf = open_memstream(&text, &len);
   int ch;
   while ((ch = fgetc(in)) != EOF)
      fputc(ch, buf);
   fclose(in);
   fclose(buf);
   int status = 0;
   waitpid(pid, &status, 0);
   if (WIFEXITED(status) && WEXITSTATUS(status) == 0 && len > 0) {
      fputs(text, stdout);
      ok++;
   } else {
      fprintf(stderr, "refused by Mesa's compiler: %s %s %u\n", kind, name,
              bits);
      refused++;
   }
   free(text);
}

/* --- encodings: Mesa's disassembler over swept instruction words --- */

/* Every value of the first 16 bits, each with a few pseudo-random tails:
 * the words Mesa's disassembler decodes with no error, at most a few of each
 * shape of line (its digits blurred) for each mnemonic. The table of the
 * translator is checked against these lines for the instructions it holds
 * that the programs above do not reach.
 */
static int
encodings(void)
{
   uint64_t state = 0x9e3779b97f4a7c15ull;
   struct {
      char name[16];
      unsigned count;
   } seen[256];
   unsigned nseen = 0;
   char shapes[8192][64];
   unsigned nshapes = 0;

   for (unsigned first = 0; first < 65536; ++first) {
      for (unsigned t = 0; t < 12; ++t) {
         uint8_t word[32] = {0};
         word[0] = first & 0xff;
         word[1] = first >> 8;
         /* Dense tails, and sparse ones (the AND of three draws), which
          * reach the instructions that have many bits that must be zero.
          */
         for (unsigned i = 2; i < 16; ++i) {
            uint8_t b = 0xff;
            for (unsigned d = 0; d < (t & 1 ? 3 : 1); ++d) {
               state ^= state << 13;
               state ^= state >> 7;
               state ^= state << 17;
               b &= state >> 24;
            }
            word[i] = b;
         }
         char *text = NULL;
         size_t size = 0;
         FILE *fp = open_memstream(&text, &size);
         signed n = agx2_disassemble_instr((BITSET_WORD *)word, fp, 0, true);
         fclose(fp);
         if (n <= 0 || size < 30) {
            free(text);
            continue;
         }
         /* The mnemonic and the shape of the line after the bytes. */
         char *body = text + 28;
         char name[16] = {0};
         sscanf(body, "%15s", name);
         char shape[64] = {0};
         unsigned k = 0;
         for (char *c = body; *c && *c != '\n' && k < 63; ++c)
            shape[k++] = (*c >= '0' && *c <= '9') ? '#' : *c;
         unsigned j;
         for (j = 0; j < nseen && strcmp(seen[j].name, name); ++j)
            ;
         if (j == nseen && nseen < 256) {
            strcpy(seen[nseen].name, name);
            seen[nseen++].count = 0;
         }
         bool known = false;
         for (unsigned i = 0; i < nshapes && !known; ++i)
            known = !strcmp(shapes[i], shape);
         if (j < nseen && !known && seen[j].count < 48 && nshapes < 8192) {
            strcpy(shapes[nshapes++], shape);
            seen[j].count++;
            printf("{\"bytes\":\"");
            for (signed i = 0; i < n; ++i)
               printf("%02x", word[i]);
            printf("\",\"line\":");
            text[strcspn(text, "\n")] = 0;
            json_string(stdout, text);
            printf("}\n");
         }
         free(text);
      }
   }
   fprintf(stderr, "encodings: %u shapes of %u mnemonics\n", nshapes, nseen);
   return 0;
}

static const char *int_ops[] = {
   "iadd", "isub", "imul", "ineg", "iabs", "ishl", "ishr", "ushr", "iand",
   "ior", "ixor", "inot", "imin", "imax", "umin", "umax", "ieq", "ine", "ilt",
   "ige", "ult", "uge", "bcsel", "bit_count", "bitfield_reverse",
   "ufind_msb", "ifind_msb", "find_lsb", "ubitfield_extract",
   "ibitfield_extract", "bitfield_insert", "imul_high", "umul_high",
   "iadd_sat", "uadd_sat", "isub_sat", "usub_sat", "udiv", "idiv", "umod",
   "irem", "imod", "uhadd", "ihadd", "urhadd", "irhadd", "isign",
   "i2f32", "u2f32", "i2f16", "u2f16", "i2i16", "u2u16", "i2i32", "u2u32",
   NULL};

static const char *float_ops[] = {
   "fadd", "fsub", "fmul", "ffma", "fneg", "fabs", "fsat", "fmin", "fmax",
   "feq", "fneu", "flt", "fge", "ffloor", "fceil", "ftrunc", "fround_even",
   "ffract", "frcp", "frsq", "fsqrt", "fexp2", "flog2", "fsin", "fcos",
   "fpow", "fdiv", "fsign", "f2i32", "f2u32", "f2i16", "f2u16", "f2f16",
   "f2f16_rtz", "f2f16_rtne", "f2f32", "fisfinite", "fisnormal", NULL};

static const char *cf_programs[] = {
   "if_else", "if_only", "if_nested", "if_float", "loop_count",
   "loop_continue", "loop_nested", "loop_in_if", "loop_break_nested", NULL};

int
main(int argc, char **argv)
{
   if (argc > 1 && !strcmp(argv[1], "--encodings"))
      return encodings();

   int fd = open("/dev/dri/renderD128", O_RDWR | O_CLOEXEC);
   if (fd < 0) {
      perror("open (is the asahi drm-shim preloaded?)");
      return 1;
   }
   close(fd);
   glsl_type_singleton_init_or_ref();

   for (unsigned bits = 32; bits >= 16; bits -= 16) {
      for (const char **o = int_ops; *o; ++o)
         run("alu", *o, bits);
      for (const char **o = float_ops; *o; ++o)
         run("alu", *o, bits);
   }
   for (const char **o = cf_programs; *o; ++o)
      run("cf", *o, 32);

   fprintf(stderr, "programs: %u, refused: %u\n", ok, refused);
   return 0;
}
