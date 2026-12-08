/*
 * The generated corpus of GD5 for asahi GZ9 (hv/docs/plans/phase-asahi/
 * GS1-GPU.md): fragment programs of varyings, blending, discard, depth and
 * stencil and multisampling, built here as NIR and compiled by Mesa's own
 * AGX compiler with the fragment lowerings the GL driver runs.
 *
 * This file is ours. It links against the static libraries of a Mesa build
 * at the pin of GW2 (mesa-26.3.1) and calls Mesa's functions; it copies none
 * of Mesa's code. It runs under Mesa's asahi drm-shim, so no GPU and no
 * device node of the host is opened.
 *
 * Each program writes render target 0, whose format is in its line. It
 * reads, as uniforms reserved for it (reserved_preamble 12):
 *
 *    halves 4-5   u0, a 32-bit float (an offset in x, a blend factor)
 *    halves 6-7   u1, a 32-bit float (an offset in y)
 *    half   8     the provoking vertex of the draw (1 is the first of a fan)
 *    half   9     whether this shader part runs the depth/stencil tests
 *    halves 10-11 u2, a 32-bit integer (a stencil value, a sample index)
 *
 * The GL driver loads the provoking vertex and the tests flag from its
 * system value table through memory (slice 5); here they are uniforms, so
 * that the programs need nothing but slice 4.
 *
 * The harness of the translator (tests/vary.rs) knows what each named
 * program means and checks the translation computes it. Each program's line
 * carries the coefficient register bindings Mesa chose (cf_base, slot,
 * offset, count, smooth, perspective), which the translation needs.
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

/* --- the inputs --- */

static nir_def *
bary(nir_builder *b, const char *where, enum glsl_interp_mode mode)
{
   if (!strcmp(where, "centroid"))
      return nir_load_barycentric_centroid(b, 32, .interp_mode = mode);
   if (!strcmp(where, "sample2"))
      return nir_load_barycentric_at_sample(b, 32, nir_imm_int(b, 2),
                                            .interp_mode = mode);
   if (!strcmp(where, "sample_u"))
      return nir_load_barycentric_at_sample(
         b, 32, nir_load_preamble(b, 1, 32, .base = 10), .interp_mode = mode);
   if (!strcmp(where, "offset"))
      return nir_load_barycentric_at_offset(
         b, 32,
         nir_vec2(b, nir_load_preamble(b, 1, 32, .base = 4),
                  nir_load_preamble(b, 1, 32, .base = 6)),
         .interp_mode = mode);
   return nir_load_barycentric_pixel(b, 32, .interp_mode = mode);
}

static nir_def *
varying(nir_builder *b, unsigned slot, unsigned comps, unsigned component,
        const char *where, enum glsl_interp_mode mode)
{
   b->shader->info.inputs_read |= BITFIELD64_BIT(slot);
   if (mode == INTERP_MODE_FLAT)
      return nir_load_input(b, comps, 32, nir_imm_int(b, 0),
                            .component = component,
                            .dest_type = nir_type_float32,
                            .io_semantics.location = slot,
                            .io_semantics.num_slots = 1);
   return nir_load_interpolated_input(b, comps, 32, bary(b, where, mode),
                                      nir_imm_int(b, 0),
                                      .component = component,
                                      .dest_type = nir_type_float32,
                                      .io_semantics.location = slot,
                                      .io_semantics.num_slots = 1);
}

static nir_def *
pad4(nir_builder *b, nir_def *v)
{
   nir_def *c[4];
   for (unsigned i = 0; i < 4; ++i)
      c[i] = i < v->num_components ? nir_channel(b, v, i) : nir_imm_float(b, 0);
   return nir_vec(b, c, 4);
}

static void
out_rt0(nir_builder *b, nir_def *v, nir_alu_type type)
{
   nir_store_output(b, v, nir_imm_int(b, 0), .write_mask = 0xf,
                    .src_type = type,
                    .io_semantics.location = FRAG_RESULT_DATA0,
                    .io_semantics.num_slots = 1);
   b->shader->info.outputs_written |= BITFIELD64_BIT(FRAG_RESULT_DATA0);
}

/* The colour of render target 0 as it is in the tile (framebuffer fetch). */
static nir_def *
dst_rt0(nir_builder *b, nir_alu_type type)
{
   b->shader->info.fs.uses_fbfetch_output = true;
   b->shader->info.outputs_read |= BITFIELD64_BIT(FRAG_RESULT_DATA0);
   return nir_load_output(b, 4, 32, nir_imm_int(b, 0), .dest_type = type,
                          .io_semantics.location = FRAG_RESULT_DATA0,
                          .io_semantics.num_slots = 1,
                          .io_semantics.fb_fetch_output = 1);
}

static void
out_z(nir_builder *b, nir_def *z)
{
   nir_store_output(b, z, nir_imm_int(b, 0), .write_mask = 1,
                    .src_type = nir_type_float32,
                    .io_semantics.location = FRAG_RESULT_DEPTH,
                    .io_semantics.num_slots = 1);
   b->shader->info.outputs_written |= BITFIELD64_BIT(FRAG_RESULT_DEPTH);
}

static void
out_s(nir_builder *b, nir_def *s)
{
   nir_store_output(b, s, nir_imm_int(b, 0), .write_mask = 1,
                    .src_type = nir_type_uint32,
                    .io_semantics.location = FRAG_RESULT_STENCIL,
                    .io_semantics.num_slots = 1);
   b->shader->info.outputs_written |= BITFIELD64_BIT(FRAG_RESULT_STENCIL);
}

/* --- the programs --- */

struct program {
   const char *name;
   enum pipe_format format;
   unsigned samples;
};

static const struct program programs[] = {
   /* iter and iterproj */
   {"smooth", PIPE_FORMAT_R32G32B32A32_FLOAT, 1},
   {"noperspective", PIPE_FORMAT_R32G32B32A32_FLOAT, 1},
   {"centroid", PIPE_FORMAT_R32G32B32A32_FLOAT, 1},
   {"centroid_noperspective", PIPE_FORMAT_R32G32B32A32_FLOAT, 1},
   {"sample2", PIPE_FORMAT_R32G32B32A32_FLOAT, 4},
   {"sample_u", PIPE_FORMAT_R32G32B32A32_FLOAT, 4},
   {"two_varyings", PIPE_FORMAT_R32G32B32A32_FLOAT, 1},
   {"frag_zw", PIPE_FORMAT_R32G32B32A32_FLOAT, 1},
   {"smooth_half", PIPE_FORMAT_R16G16B16A16_FLOAT, 1},
   /* ldcf */
   {"flat", PIPE_FORMAT_R32G32B32A32_FLOAT, 1},
   {"flat_and_smooth", PIPE_FORMAT_R32G32B32A32_FLOAT, 1},
   {"at_offset", PIPE_FORMAT_R32G32B32A32_FLOAT, 1},
   {"at_offset_noperspective", PIPE_FORMAT_R32G32B32A32_FLOAT, 1},
   /* ld_tile */
   {"blend_rgba8", PIPE_FORMAT_R8G8B8A8_UNORM, 1},
   {"blend_rgba16f", PIPE_FORMAT_R16G16B16A16_FLOAT, 1},
   {"blend_rgba32f", PIPE_FORMAT_R32G32B32A32_FLOAT, 1},
   {"blend_rgba8_ms4", PIPE_FORMAT_R8G8B8A8_UNORM, 4},
   {"add_r32ui", PIPE_FORMAT_R32G32B32A32_UINT, 1},
   /* sample_mask */
   {"discard_if", PIPE_FORMAT_R32G32B32A32_FLOAT, 1},
   {"discard_if_tests", PIPE_FORMAT_R32G32B32A32_FLOAT, 1},
   {"discard_in_branch", PIPE_FORMAT_R32G32B32A32_FLOAT, 1},
   {"discard_always", PIPE_FORMAT_R32G32B32A32_FLOAT, 1},
   {"discard_if_ms4", PIPE_FORMAT_R32G32B32A32_FLOAT, 4},
   /* zs_emit */
   {"depth", PIPE_FORMAT_R32G32B32A32_FLOAT, 1},
   {"stencil", PIPE_FORMAT_R32G32B32A32_FLOAT, 1},
   {"depth_stencil", PIPE_FORMAT_R32G32B32A32_FLOAT, 1},
   {"depth_discard", PIPE_FORMAT_R32G32B32A32_FLOAT, 1},
   {"depth_ms4", PIPE_FORMAT_R32G32B32A32_FLOAT, 4},
   /* dfdx and dfdy (GZ9d): straight, in 16 bits, in a branch, in a loop */
   {"dfdx", PIPE_FORMAT_R32G32B32A32_FLOAT, 1},
   {"dfdx_half", PIPE_FORMAT_R16G16B16A16_FLOAT, 1},
   {"dfdx_in_branch", PIPE_FORMAT_R32G32B32A32_FLOAT, 1},
   {"dfdx_in_loop", PIPE_FORMAT_R32G32B32A32_FLOAT, 1},
   {NULL},
};

static void
build(nir_builder *b, const char *name)
{
   const unsigned V0 = VARYING_SLOT_VAR0, V1 = VARYING_SLOT_VAR1;
   nir_def *u0 = nir_load_preamble(b, 1, 32, .base = 4);

   if (!strcmp(name, "smooth")) {
      out_rt0(b, varying(b, V0, 4, 0, "pixel", INTERP_MODE_SMOOTH),
              nir_type_float32);
   } else if (!strcmp(name, "noperspective")) {
      out_rt0(b, varying(b, V0, 4, 0, "pixel", INTERP_MODE_NOPERSPECTIVE),
              nir_type_float32);
   } else if (!strcmp(name, "centroid")) {
      out_rt0(b, varying(b, V0, 4, 0, "centroid", INTERP_MODE_SMOOTH),
              nir_type_float32);
   } else if (!strcmp(name, "centroid_noperspective")) {
      out_rt0(b, varying(b, V0, 4, 0, "centroid", INTERP_MODE_NOPERSPECTIVE),
              nir_type_float32);
   } else if (!strcmp(name, "sample2")) {
      out_rt0(b, varying(b, V0, 4, 0, "sample2", INTERP_MODE_SMOOTH),
              nir_type_float32);
   } else if (!strcmp(name, "sample_u")) {
      out_rt0(b, varying(b, V0, 4, 0, "sample_u", INTERP_MODE_SMOOTH),
              nir_type_float32);
   } else if (!strcmp(name, "two_varyings")) {
      /* VAR0.xy smooth, VAR1.zw noperspective, at components 2 and 3. */
      nir_def *a = varying(b, V0, 2, 0, "pixel", INTERP_MODE_SMOOTH);
      nir_def *c = varying(b, V1, 2, 2, "pixel", INTERP_MODE_NOPERSPECTIVE);
      out_rt0(b,
              nir_vec4(b, nir_channel(b, a, 0), nir_channel(b, a, 1),
                       nir_channel(b, c, 0), nir_channel(b, c, 1)),
              nir_type_float32);
   } else if (!strcmp(name, "frag_zw")) {
      out_rt0(b,
              pad4(b, nir_vec2(b, nir_load_frag_coord_z(b),
                               nir_load_frag_coord_w(b))),
              nir_type_float32);
   } else if (!strcmp(name, "smooth_half")) {
      nir_def *v = varying(b, V0, 4, 0, "pixel", INTERP_MODE_SMOOTH);
      out_rt0(b, nir_f2f16(b, v), nir_type_float16);
   } else if (!strcmp(name, "flat")) {
      out_rt0(b, varying(b, V0, 4, 0, "pixel", INTERP_MODE_FLAT),
              nir_type_float32);
   } else if (!strcmp(name, "flat_and_smooth")) {
      nir_def *f = varying(b, V0, 2, 0, "pixel", INTERP_MODE_FLAT);
      nir_def *s = varying(b, V1, 2, 0, "pixel", INTERP_MODE_SMOOTH);
      out_rt0(b,
              nir_vec4(b, nir_channel(b, f, 0), nir_channel(b, f, 1),
                       nir_channel(b, s, 0), nir_channel(b, s, 1)),
              nir_type_float32);
   } else if (!strcmp(name, "at_offset")) {
      out_rt0(b, pad4(b, varying(b, V0, 2, 0, "offset", INTERP_MODE_SMOOTH)),
              nir_type_float32);
   } else if (!strcmp(name, "at_offset_noperspective")) {
      out_rt0(b,
              pad4(b, varying(b, V0, 2, 0, "offset",
                              INTERP_MODE_NOPERSPECTIVE)),
              nir_type_float32);
   } else if (!strncmp(name, "blend_", 6)) {
      /* src * u0 + dst * (1 - u0), the colour a varying */
      nir_def *src = varying(b, V0, 4, 0, "pixel", INTERP_MODE_SMOOTH);
      nir_def *dst = dst_rt0(b, nir_type_float32);
      nir_def *k = nir_fsub_imm(b, 1.0, u0);
      out_rt0(b, nir_ffma(b, src, u0, nir_fmul(b, dst, k)), nir_type_float32);
   } else if (!strcmp(name, "add_r32ui")) {
      /* dst + (u2, 1, 2, 3) */
      nir_def *dst = dst_rt0(b, nir_type_uint32);
      nir_def *u2 = nir_load_preamble(b, 1, 32, .base = 10);
      out_rt0(b,
              nir_iadd(b, dst,
                       nir_vec4(b, u2, nir_imm_int(b, 1), nir_imm_int(b, 2),
                                nir_imm_int(b, 3))),
              nir_type_uint32);
   } else if (!strncmp(name, "discard_if", 10) || !strcmp(name, "depth_discard")) {
      /* discard where VAR0.x < u0, else the varying */
      nir_def *v = varying(b, V0, 4, 0, "pixel", INTERP_MODE_SMOOTH);
      b->shader->info.fs.uses_discard = true;
      nir_demote_if(b, nir_flt(b, nir_channel(b, v, 0), u0));
      if (!strcmp(name, "depth_discard"))
         out_z(b, nir_channel(b, v, 1));
      out_rt0(b, v, nir_type_float32);
   } else if (!strcmp(name, "discard_in_branch")) {
      /* if (VAR0.y > u1) { if (VAR0.x < u0) discard; }, then the varying */
      nir_def *v = varying(b, V0, 4, 0, "pixel", INTERP_MODE_SMOOTH);
      nir_def *u1 = nir_load_preamble(b, 1, 32, .base = 6);
      b->shader->info.fs.uses_discard = true;
      nir_push_if(b, nir_flt(b, u1, nir_channel(b, v, 1)));
      nir_demote_if(b, nir_flt(b, nir_channel(b, v, 0), u0));
      nir_pop_if(b, NULL);
      out_rt0(b, v, nir_type_float32);
   } else if (!strcmp(name, "discard_always")) {
      nir_def *v = varying(b, V0, 4, 0, "pixel", INTERP_MODE_SMOOTH);
      b->shader->info.fs.uses_discard = true;
      nir_demote(b);
      out_rt0(b, v, nir_type_float32);
   } else if (!strncmp(name, "depth", 5) || !strcmp(name, "stencil")) {
      nir_def *v = varying(b, V0, 4, 0, "pixel", INTERP_MODE_SMOOTH);
      if (strcmp(name, "stencil"))
         out_z(b, nir_channel(b, v, 2));
      if (strstr(name, "stencil"))
         out_s(b, nir_load_preamble(b, 1, 32, .base = 10));
      out_rt0(b, v, nir_type_float32);
   } else if (!strcmp(name, "dfdx")) {
      /* (dFdx(x), dFdy(y), dFdx(z * z), dFdy(w * x)) of VAR0 */
      nir_def *v = varying(b, V0, 4, 0, "pixel", INTERP_MODE_SMOOTH);
      nir_def *x = nir_channel(b, v, 0), *y = nir_channel(b, v, 1);
      nir_def *z = nir_channel(b, v, 2), *w = nir_channel(b, v, 3);
      out_rt0(b,
              nir_vec4(b, nir_ddx(b, x), nir_ddy(b, y),
                       nir_ddx(b, nir_fmul(b, z, z)),
                       nir_ddy(b, nir_fmul(b, w, x))),
              nir_type_float32);
   } else if (!strcmp(name, "dfdx_half")) {
      /* (dFdx(x), dFdy(y), 0, 0) of VAR0 in 16 bits */
      nir_def *v = nir_f2f16(b, varying(b, V0, 2, 0, "pixel",
                                        INTERP_MODE_SMOOTH));
      nir_def *zero = nir_imm_float16(b, 0.0);
      out_rt0(b,
              nir_vec4(b, nir_ddx(b, nir_channel(b, v, 0)),
                       nir_ddy(b, nir_channel(b, v, 1)), zero, zero),
              nir_type_float16);
   } else if (!strcmp(name, "dfdx_in_branch")) {
      /* if (VAR0.y > u1) { a = dFdx(x * x); if (a < u0) discard; the
       * colour is (a, dFdy(x * y), z, w) }, else VAR0. The discard keeps
       * the branch: Mesa would make a select of a branch of arithmetic. */
      nir_def *v = varying(b, V0, 4, 0, "pixel", INTERP_MODE_SMOOTH);
      nir_def *u1 = nir_load_preamble(b, 1, 32, .base = 6);
      nir_def *x = nir_channel(b, v, 0), *y = nir_channel(b, v, 1);
      b->shader->info.fs.uses_discard = true;
      nir_push_if(b, nir_flt(b, u1, y));
      nir_def *a = nir_ddx(b, nir_fmul(b, x, x));
      nir_demote_if(b, nir_flt(b, a, u0));
      nir_def *d = nir_vec4(b, a, nir_ddy(b, nir_fmul(b, x, y)),
                            nir_channel(b, v, 2), nir_channel(b, v, 3));
      nir_push_else(b, NULL);
      nir_pop_if(b, NULL);
      out_rt0(b, nir_if_phi(b, d, v), nir_type_float32);
   } else if (!strcmp(name, "dfdx_in_loop")) {
      /* for (i = 0; i < u2; ++i) a += dFdx(x * x * (i + 1)); the colour
       * is (a, dFdy(y), 0, 0) */
      nir_def *v = varying(b, V0, 4, 0, "pixel", INTERP_MODE_SMOOTH);
      nir_def *u2 = nir_load_preamble(b, 1, 32, .base = 10);
      nir_def *x = nir_channel(b, v, 0), *y = nir_channel(b, v, 1);
      nir_variable *i =
         nir_local_variable_create(b->impl, glsl_int_type(), "i");
      nir_variable *a =
         nir_local_variable_create(b->impl, glsl_float_type(), "a");
      nir_store_var(b, i, nir_imm_int(b, 0), 1);
      nir_store_var(b, a, nir_imm_float(b, 0.0), 1);
      nir_loop *loop = nir_push_loop(b);
      {
         nir_def *n = nir_load_var(b, i);
         nir_break_if(b, nir_ige(b, n, u2));
         nir_def *k = nir_i2f32(b, nir_iadd_imm(b, n, 1));
         nir_def *d = nir_ddx(b, nir_fmul(b, nir_fmul(b, x, x), k));
         nir_store_var(b, a, nir_fadd(b, nir_load_var(b, a), d), 1);
         nir_store_var(b, i, nir_iadd_imm(b, n, 1), 1);
      }
      nir_pop_loop(b, loop);
      nir_def *zero = nir_imm_float(b, 0.0);
      out_rt0(b, nir_vec4(b, nir_load_var(b, a), nir_ddy(b, y), zero, zero),
              nir_type_float32);
   } else {
      fprintf(stderr, "no program %s\n", name);
      exit(2);
   }
}

/* The system values the GL driver loads through memory, as uniforms. */
static bool
sysvals_as_uniforms(nir_builder *b, nir_intrinsic_instr *intr, void *data)
{
   b->cursor = nir_before_instr(&intr->instr);
   nir_def *v;
   if (intr->intrinsic == nir_intrinsic_load_is_first_fan_agx)
      v = nir_ieq_imm(b, nir_load_preamble(b, 1, 16, .base = 8), 1);
   else if (intr->intrinsic == nir_intrinsic_load_shader_part_tests_zs_agx)
      v = nir_load_preamble(b, 1, 16, .base = 9);
   else
      return false;
   nir_def_replace(&intr->def, v);
   return true;
}

/* --- compile and print --- */

static void
compile(FILE *out, const struct program *p)
{
   nir_builder b = nir_builder_init_simple_shader(MESA_SHADER_FRAGMENT,
                                                  &agx_nir_options, "gz9");
   b.shader->info.fs.untyped_color_outputs = true;
   build(&b, p->name);

   enum pipe_format format = p->format;
   struct agx_tilebuffer_layout tib =
      agx_build_tilebuffer_layout(&format, 1, p->samples, false);
   struct agx_shader_key key = {
      .reserved_preamble = 12,
   };

   nir_shader *s = b.shader;
   agx_preprocess_nir(s);
   /* The fragment lowerings of the GL driver's agx_compile_variant, in its
    * order, with the tile buffer lowered in the shader (no epilog), as for
    * a shader that reads its output.
    */
   NIR_PASS(_, s, agx_nir_lower_discard_zs_emit);
   unsigned bindless_base = 0;
   NIR_PASS(_, s, agx_nir_lower_tilebuffer, &tib, NULL, &bindless_base, NULL,
            NULL);
   NIR_PASS(_, s, agx_nir_lower_sample_mask);
   NIR_PASS(_, s, agx_nir_lower_interpolation);
   NIR_PASS(_, s, nir_shader_intrinsics_pass, sysvals_as_uniforms,
            nir_metadata_control_flow, NULL);

   struct agx_shader_part bin;
   agx_compile_shader_nir(s, &key, &bin);
   const uint8_t *code = bin.binary;
   unsigned size = bin.info.binary_size;
   const struct agx_varyings_fs *vf = &bin.info.varyings.fs;

   fprintf(out, "{\"kind\":\"vary\",\"name\":\"%s\",\"format\":\"%s\","
                "\"samples\":%u,",
           p->name, util_format_short_name(p->format), p->samples);
   fprintf(out,
           "\"reserved_preamble\":12,\"tib_offset\":%u,\"push_count\":%u,"
           "\"nr_gprs\":%u,\"has_preamble\":%s,\"preamble_offset\":%u,"
           "\"main_offset\":%u,\"binary_size\":%u,\"rodata_size\":%u,",
           agx_tilebuffer_offset_B(&tib, 0), bin.info.push_count,
           bin.info.nr_gprs, bin.info.has_preamble ? "true" : "false",
           bin.info.preamble_offset, bin.info.main_offset, size,
           bin.info.rodata.size_16);
   fprintf(out, "\"nr_cf\":%u,\"reads_z\":%s,\"cf\":[", vf->nr_cf,
           vf->reads_z ? "true" : "false");
   for (unsigned i = 0; i < vf->nr_bindings; ++i) {
      const struct agx_cf_binding *c = &vf->bindings[i];
      fprintf(out,
              "%s{\"cf_base\":%u,\"slot\":%u,\"offset\":%u,\"count\":%u,"
              "\"smooth\":%s,\"perspective\":%s}",
              i ? "," : "", c->cf_base, (unsigned)c->slot, c->offset, c->count,
              c->smooth ? "true" : "false", c->perspective ? "true" : "false");
   }
   fprintf(out, "],\"code\":\"");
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
run(const struct program *p)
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
      compile(fp, p);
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
      fprintf(stderr, "refused by Mesa's compiler: %s\n", p->name);
      refused++;
   }
   free(text);
}

int
main(void)
{
   int fd = open("/dev/dri/renderD128", O_RDWR | O_CLOEXEC);
   if (fd < 0) {
      perror("open (is the asahi drm-shim preloaded?)");
      return 1;
   }
   close(fd);
   glsl_type_singleton_init_or_ref();

   for (const struct program *p = programs; p->name; ++p)
      run(p);

   fprintf(stderr, "programs: %u, refused: %u\n", ok, refused);
   return 0;
}
