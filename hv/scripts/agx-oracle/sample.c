/*
 * The generated corpus of GD5 for asahi GZ10c (hv/docs/plans/phase-asahi/
 * GS1-GPU.md, GZ10-REPORT.md S3): fragment programs that sample textures
 * in every mode `smpf` and `smpi` take, built here as NIR and compiled by
 * Mesa's own AGX compiler with the texture lowerings the GL driver runs
 * (agx_nir_lower_texture_early, then agx_nir_lower_texture).
 *
 * This file is ours. It links against the static libraries of a Mesa build
 * at the pin of GW2 (mesa-26.3.1) and calls Mesa's functions; it copies none
 * of Mesa's code. It runs under Mesa's asahi drm-shim, so no GPU and no
 * device node of the host is opened.
 *
 * Each program writes render target 0, whose format is in its line. It
 * reads the texture coordinate from the smooth varying VAR0, and, as
 * uniforms reserved for it (reserved_preamble 12):
 *
 *    halves 4-5   u0, a 32-bit float (a bias, a level, a gradient)
 *    halves 6-7   u1, a 32-bit float (a gradient, a minimum level)
 *    halves 8-9   u2, a 32-bit float (a depth reference)
 *    halves 10-11 u3, a 32-bit integer (a sample index, a level)
 *
 * Textures are bound, texture i at state slot i; sampler i is at slot i+1,
 * because the lowering keeps slot 0 for texel fetches. An array texture is
 * sampled with AGX_TEXTURE_FLAG_NO_CLAMP: the clamp of the layer and the
 * robustness of a fetch read the texture descriptor through memory, which
 * is slice 5 of GP-c, not slice 4.
 *
 * The harness of the translator (tests/sample.rs) knows what each named
 * program means and checks that the translation asks the host for the same
 * sample.
 */

#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

#include "asahi/compiler/agx_compile.h"
#include "asahi/compiler/agx_nir.h"
#include "asahi/compiler/agx_nir_texture.h"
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
varying(nir_builder *b)
{
   b->shader->info.inputs_read |= BITFIELD64_BIT(VARYING_SLOT_VAR0);
   return nir_load_interpolated_input(
      b, 4, 32,
      nir_load_barycentric_pixel(b, 32, .interp_mode = INTERP_MODE_SMOOTH),
      nir_imm_int(b, 0), .component = 0, .dest_type = nir_type_float32,
      .io_semantics.location = VARYING_SLOT_VAR0,
      .io_semantics.num_slots = 1);
}

static nir_def *
uf(nir_builder *b, unsigned n)
{
   return nir_load_preamble(b, 1, 32, .base = 4 + 2 * n);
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

/* --- one texture instruction --- */

struct tex {
   nir_texop op;
   enum glsl_sampler_dim dim;
   bool array, shadow;
   nir_alu_type type;
   unsigned texture, sampler, component;
   uint32_t flags;
   nir_def *coord, *lod, *bias, *min_lod, *comparator, *ddx, *ddy, *offset,
      *ms_index;
};

static nir_def *
tex(nir_builder *b, struct tex t)
{
   struct {
      nir_tex_src_type type;
      nir_def *def;
   } srcs[] = {
      {nir_tex_src_coord, t.coord},
      {nir_tex_src_lod, t.lod},
      {nir_tex_src_bias, t.bias},
      {nir_tex_src_min_lod, t.min_lod},
      {nir_tex_src_comparator, t.comparator},
      {nir_tex_src_ddx, t.ddx},
      {nir_tex_src_ddy, t.ddy},
      {nir_tex_src_offset, t.offset},
      {nir_tex_src_ms_index, t.ms_index},
   };
   unsigned n = 0;
   for (unsigned i = 0; i < ARRAY_SIZE(srcs); ++i)
      n += srcs[i].def != NULL;
   nir_tex_instr *instr = nir_tex_instr_create(b->shader, n);
   instr->op = t.op;
   instr->sampler_dim = t.dim;
   instr->is_array = t.array;
   instr->is_shadow = t.shadow;
   /* A shadow gather keeps its four results, as GLSL's frontend gives it
    * (glsl_to_nir: new style when the result is a scalar).
    */
   instr->is_new_style_shadow = t.shadow && t.op != nir_texop_tg4;
   instr->dest_type = t.type ? t.type : nir_type_float32;
   instr->texture_index = t.texture;
   instr->sampler_index = t.sampler;
   instr->component = t.component;
   instr->backend_flags = t.flags;
   instr->coord_components = t.coord->num_components;
   n = 0;
   for (unsigned i = 0; i < ARRAY_SIZE(srcs); ++i) {
      if (srcs[i].def)
         instr->src[n++] = nir_tex_src_for_ssa(srcs[i].type, srcs[i].def);
   }
   nir_def_init(&instr->instr, &instr->def, nir_tex_instr_dest_size(instr),
                32);
   nir_builder_instr_insert(b, &instr->instr);
   BITSET_SET(b->shader->info.textures_used, t.texture);
   if (t.op != nir_texop_txf && t.op != nir_texop_txf_ms)
      BITSET_SET(b->shader->info.samplers_used, t.sampler);
   return &instr->def;
}

/* --- the programs --- */

struct program {
   const char *name;
   enum pipe_format format;
};

#define F32 PIPE_FORMAT_R32G32B32A32_FLOAT
static const struct program programs[] = {
   /* implicit level */
   {"tex_2d", F32},
   {"tex_1d", F32},
   {"tex_3d", F32},
   {"tex_cube", F32},
   {"tex_2d_array", F32},
   {"tex_cube_array", F32},
   {"tex_two", F32},
   {"tex_half", PIPE_FORMAT_R16G16B16A16_FLOAT},
   /* bias */
   {"bias", F32},
   {"bias_min", F32},
   /* explicit level */
   {"lod", F32},
   {"lod_zero", F32},
   {"lod_cube", F32},
   /* gradients */
   {"grad_2d", F32},
   {"grad_3d", F32},
   {"grad_min", F32},
   {"grad_2d_array", F32},
   /* shadow compare */
   {"shadow_2d", F32},
   {"shadow_lod", F32},
   {"shadow_bias", F32},
   {"shadow_cube", F32},
   {"shadow_2d_array", F32},
   /* gather */
   {"gather_r", F32},
   {"gather_g", F32},
   {"gather_a", F32},
   {"gather_shadow", F32},
   {"gather_int", PIPE_FORMAT_R32G32B32A32_SINT},
   /* offsets */
   {"offset", F32},
   {"offset_lod", F32},
   {"offset_grad", F32},
   {"offset_shadow", F32},
   {"offset_gather", F32},
   {"offset_gather_u", F32},
   /* texel fetch */
   {"txf", F32},
   {"txf_lod", F32},
   {"txf_offset", F32},
   {"txf_array", F32},
   {"txf_3d", F32},
   {"txf_ms", F32},
   {"txf_uint", PIPE_FORMAT_R32G32B32A32_UINT},
   /* an implicit level in control flow (GZ9d, GR3) */
   {"tex_in_branch", F32},
   {"bias_in_branch", F32},
   {"tex_in_loop", F32},
   {NULL},
};

static nir_def *
chans(nir_builder *b, nir_def *v, unsigned n)
{
   return nir_trim_vector(b, v, n);
}

static void
build(nir_builder *b, const char *name)
{
   nir_def *v = varying(b);
   nir_def *u0 = uf(b, 0), *u1 = uf(b, 1), *u2 = uf(b, 2), *u3 = uf(b, 3);
   nir_def *xy = chans(b, v, 2), *xyz = chans(b, v, 3);
   const enum glsl_sampler_dim D2 = GLSL_SAMPLER_DIM_2D,
                               D3 = GLSL_SAMPLER_DIM_3D,
                               CUBE = GLSL_SAMPLER_DIM_CUBE;
   const uint32_t NC = AGX_TEXTURE_FLAG_NO_CLAMP;
   nir_def *r;
   nir_alu_type out = nir_type_float32;
   /* An integer coordinate: the varying truncated. */
   nir_def *ixy = nir_f2i32(b, xy);

   if (!strcmp(name, "tex_2d")) {
      r = tex(b, (struct tex){nir_texop_tex, D2, .coord = xy});
   } else if (!strcmp(name, "tex_1d")) {
      r = tex(b, (struct tex){nir_texop_tex, GLSL_SAMPLER_DIM_1D,
                              .coord = chans(b, v, 1)});
   } else if (!strcmp(name, "tex_3d")) {
      r = tex(b, (struct tex){nir_texop_tex, D3, .coord = xyz});
   } else if (!strcmp(name, "tex_cube")) {
      r = tex(b, (struct tex){nir_texop_tex, CUBE, .coord = xyz});
   } else if (!strcmp(name, "tex_2d_array")) {
      r = tex(b, (struct tex){nir_texop_tex, D2, .array = true, .flags = NC,
                              .coord = xyz});
   } else if (!strcmp(name, "tex_cube_array")) {
      r = tex(b, (struct tex){nir_texop_tex, CUBE, .array = true, .flags = NC,
                              .coord = v});
   } else if (!strcmp(name, "tex_two")) {
      /* texture 0 with sampler 0, plus texture 2 with sampler 1 */
      nir_def *a = tex(b, (struct tex){nir_texop_tex, D2, .coord = xy});
      nir_def *c = tex(b, (struct tex){nir_texop_tex, D2, .texture = 2,
                                       .sampler = 1, .coord = xy});
      r = nir_fadd(b, a, c);
   } else if (!strcmp(name, "tex_half")) {
      r = nir_f2f16(b, tex(b, (struct tex){nir_texop_tex, D2, .coord = xy}));
      out = nir_type_float16;
   } else if (!strcmp(name, "bias")) {
      r = tex(b, (struct tex){nir_texop_txb, D2, .coord = xy, .bias = u0});
   } else if (!strcmp(name, "bias_min")) {
      r = tex(b, (struct tex){nir_texop_txb, D2, .coord = xy, .bias = u0,
                              .min_lod = u1});
   } else if (!strcmp(name, "lod")) {
      r = tex(b, (struct tex){nir_texop_txl, D2, .coord = xy, .lod = u0});
   } else if (!strcmp(name, "lod_zero")) {
      r = tex(b, (struct tex){nir_texop_txl, D2, .coord = xy,
                              .lod = nir_imm_float(b, 0)});
   } else if (!strcmp(name, "lod_cube")) {
      r = tex(b, (struct tex){nir_texop_txl, CUBE, .coord = xyz, .lod = u0});
   } else if (!strcmp(name, "grad_2d")) {
      r = tex(b, (struct tex){nir_texop_txd, D2, .coord = xy,
                              .ddx = nir_vec2(b, u0, u1),
                              .ddy = nir_vec2(b, u1, u0)});
   } else if (!strcmp(name, "grad_3d")) {
      r = tex(b, (struct tex){nir_texop_txd, D3, .coord = xyz,
                              .ddx = nir_vec3(b, u0, u1, u2),
                              .ddy = nir_vec3(b, u2, u0, u1)});
   } else if (!strcmp(name, "grad_min")) {
      r = tex(b, (struct tex){nir_texop_txd, D2, .coord = xy,
                              .ddx = nir_vec2(b, u0, u2),
                              .ddy = nir_vec2(b, u2, u0), .min_lod = u1});
   } else if (!strcmp(name, "grad_2d_array")) {
      r = tex(b, (struct tex){nir_texop_txd, D2, .array = true, .flags = NC,
                              .coord = xyz, .ddx = nir_vec2(b, u0, u1),
                              .ddy = nir_vec2(b, u1, u0)});
   } else if (!strcmp(name, "shadow_2d")) {
      r = tex(b, (struct tex){nir_texop_tex, D2, .shadow = true, .coord = xy,
                              .comparator = u2});
   } else if (!strcmp(name, "shadow_lod")) {
      r = tex(b, (struct tex){nir_texop_txl, D2, .shadow = true, .coord = xy,
                              .comparator = u2, .lod = u0});
   } else if (!strcmp(name, "shadow_bias")) {
      r = tex(b, (struct tex){nir_texop_txb, D2, .shadow = true, .coord = xy,
                              .comparator = u2, .bias = u0});
   } else if (!strcmp(name, "shadow_cube")) {
      r = tex(b, (struct tex){nir_texop_tex, CUBE, .shadow = true,
                              .coord = xyz, .comparator = u2});
   } else if (!strcmp(name, "shadow_2d_array")) {
      r = tex(b, (struct tex){nir_texop_tex, D2, .array = true, .flags = NC,
                              .shadow = true, .coord = xyz,
                              .comparator = u2});
   } else if (!strcmp(name, "gather_r")) {
      r = tex(b, (struct tex){nir_texop_tg4, D2, .coord = xy});
   } else if (!strcmp(name, "gather_g")) {
      r = tex(b, (struct tex){nir_texop_tg4, D2, .coord = xy, .component = 1});
   } else if (!strcmp(name, "gather_a")) {
      r = tex(b, (struct tex){nir_texop_tg4, D2, .coord = xy, .component = 3});
   } else if (!strcmp(name, "gather_shadow")) {
      r = tex(b, (struct tex){nir_texop_tg4, D2, .shadow = true, .coord = xy,
                              .comparator = u2});
   } else if (!strcmp(name, "gather_int")) {
      r = tex(b, (struct tex){nir_texop_tg4, D2, .type = nir_type_int32,
                              .coord = xy, .component = 2});
      out = nir_type_int32;
   } else if (!strcmp(name, "offset")) {
      r = tex(b, (struct tex){nir_texop_tex, D2, .coord = xy,
                              .offset = nir_imm_ivec2(b, 1, -2)});
   } else if (!strcmp(name, "offset_lod")) {
      r = tex(b, (struct tex){nir_texop_txl, D2, .coord = xy, .lod = u0,
                              .offset = nir_imm_ivec2(b, -8, 7)});
   } else if (!strcmp(name, "offset_grad")) {
      r = tex(b, (struct tex){nir_texop_txd, D3, .coord = xyz,
                              .ddx = nir_vec3(b, u0, u1, u2),
                              .ddy = nir_vec3(b, u2, u0, u1),
                              .offset = nir_imm_ivec3(b, 3, 0, -1)});
   } else if (!strcmp(name, "offset_shadow")) {
      r = tex(b, (struct tex){nir_texop_tex, D2, .shadow = true, .coord = xy,
                              .comparator = u2,
                              .offset = nir_imm_ivec2(b, -1, 5)});
   } else if (!strcmp(name, "offset_gather")) {
      r = tex(b, (struct tex){nir_texop_tg4, D2, .coord = xy, .component = 1,
                              .offset = nir_imm_ivec2(b, 2, -3)});
   } else if (!strcmp(name, "offset_gather_u")) {
      /* a gather's offset need not be a constant: (u3, -u3) */
      r = tex(b, (struct tex){nir_texop_tg4, D2, .coord = xy, .component = 0,
                              .offset = nir_vec2(b, u3, nir_ineg(b, u3))});
   } else if (!strcmp(name, "txf")) {
      r = tex(b, (struct tex){nir_texop_txf, D2, .coord = ixy,
                              .lod = nir_imm_int(b, 0)});
   } else if (!strcmp(name, "txf_lod")) {
      r = tex(b, (struct tex){nir_texop_txf, D2, .flags = NC, .coord = ixy,
                              .lod = u3});
   } else if (!strcmp(name, "txf_offset")) {
      r = tex(b, (struct tex){nir_texop_txf, D2, .coord = ixy,
                              .lod = nir_imm_int(b, 0),
                              .offset = nir_imm_ivec2(b, 4, -5)});
   } else if (!strcmp(name, "txf_array")) {
      r = tex(b, (struct tex){nir_texop_txf, D2, .array = true, .flags = NC,
                              .coord = nir_f2i32(b, xyz),
                              .lod = nir_imm_int(b, 0)});
   } else if (!strcmp(name, "txf_3d")) {
      r = tex(b, (struct tex){nir_texop_txf, D3, .coord = nir_f2i32(b, xyz),
                              .lod = nir_imm_int(b, 0)});
   } else if (!strcmp(name, "txf_ms")) {
      r = tex(b, (struct tex){nir_texop_txf_ms, GLSL_SAMPLER_DIM_MS,
                              .coord = ixy, .ms_index = u3});
   } else if (!strcmp(name, "txf_uint")) {
      r = tex(b, (struct tex){nir_texop_txf, D2, .type = nir_type_uint32,
                              .coord = ixy, .lod = nir_imm_int(b, 0)});
      out = nir_type_uint32;
   } else if (!strcmp(name, "tex_in_branch") ||
              !strcmp(name, "bias_in_branch")) {
      /* if (VAR0.x < u0) texture(xy) (with the bias u1), else (u2, u2,
       * u2, u2) */
      nir_push_if(b, nir_flt(b, nir_channel(b, v, 0), u0));
      nir_def *t =
         name[0] == 't'
            ? tex(b, (struct tex){nir_texop_tex, D2, .coord = xy})
            : tex(b, (struct tex){nir_texop_txb, D2, .coord = xy, .bias = u1});
      nir_push_else(b, NULL);
      nir_def *e = nir_vec4(b, u2, u2, u2, u2);
      nir_pop_if(b, NULL);
      r = nir_if_phi(b, t, e);
   } else if (!strcmp(name, "tex_in_loop")) {
      /* for (i = 0; i < u3; ++i) r += texture(xy * (i + 1)) */
      nir_variable *i =
         nir_local_variable_create(b->impl, glsl_int_type(), "i");
      nir_variable *a =
         nir_local_variable_create(b->impl, glsl_vec4_type(), "a");
      nir_store_var(b, i, nir_imm_int(b, 0), 1);
      nir_store_var(b, a, nir_imm_vec4(b, 0, 0, 0, 0), 0xf);
      nir_loop *loop = nir_push_loop(b);
      {
         nir_def *n = nir_load_var(b, i);
         nir_break_if(b, nir_ige(b, n, u3));
         nir_def *k = nir_i2f32(b, nir_iadd_imm(b, n, 1));
         nir_def *t = tex(b, (struct tex){nir_texop_tex, D2,
                                          .coord = nir_fmul(b, xy, k)});
         nir_store_var(b, a, nir_fadd(b, nir_load_var(b, a), t), 0xf);
         nir_store_var(b, i, nir_iadd_imm(b, n, 1), 1);
      }
      nir_pop_loop(b, loop);
      r = nir_load_var(b, a);
   } else {
      fprintf(stderr, "no program %s\n", name);
      exit(2);
   }
   if (out == nir_type_float32 || out == nir_type_float16)
      r = pad4(b, r);
   out_rt0(b, r, out);
}

/* --- compile and print --- */

static void
compile(FILE *out, const struct program *p)
{
   nir_builder b = nir_builder_init_simple_shader(MESA_SHADER_FRAGMENT,
                                                  &agx_nir_options, "gz10c");
   b.shader->info.fs.untyped_color_outputs = true;
   build(&b, p->name);

   enum pipe_format format = p->format;
   struct agx_tilebuffer_layout tib =
      agx_build_tilebuffer_layout(&format, 1, 1, false);
   struct agx_shader_key key = {
      .reserved_preamble = 12,
   };

   nir_shader *s = b.shader;
   /* The texture lowerings of the GL driver (agx_state.c), in its order,
    * then the fragment lowerings of vary.c.
    */
   NIR_PASS(_, s, agx_nir_lower_texture_early, false);
   NIR_PASS(_, s, agx_nir_lower_texture);
   agx_preprocess_nir(s);
   NIR_PASS(_, s, agx_nir_lower_discard_zs_emit);
   unsigned bindless_base = 0;
   NIR_PASS(_, s, agx_nir_lower_tilebuffer, &tib, NULL, &bindless_base, NULL,
            NULL);
   NIR_PASS(_, s, agx_nir_lower_sample_mask);
   NIR_PASS(_, s, agx_nir_lower_interpolation);

   struct agx_shader_part bin;
   agx_compile_shader_nir(s, &key, &bin);
   const uint8_t *code = bin.binary;
   unsigned size = bin.info.binary_size;
   const struct agx_varyings_fs *vf = &bin.info.varyings.fs;

   fprintf(out, "{\"kind\":\"sample\",\"name\":\"%s\",\"format\":\"%s\",",
           p->name, util_format_short_name(p->format));
   fprintf(out,
           "\"reserved_preamble\":12,\"tib_offset\":%u,\"push_count\":%u,"
           "\"nr_gprs\":%u,\"has_preamble\":%s,\"preamble_offset\":%u,"
           "\"main_offset\":%u,\"binary_size\":%u,\"rodata_size\":%u,",
           agx_tilebuffer_offset_B(&tib, 0), bin.info.push_count,
           bin.info.nr_gprs, bin.info.has_preamble ? "true" : "false",
           bin.info.preamble_offset, bin.info.main_offset, size,
           bin.info.rodata.size_16);
   fprintf(out, "\"nr_cf\":%u,\"cf\":[", vf->nr_cf);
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
