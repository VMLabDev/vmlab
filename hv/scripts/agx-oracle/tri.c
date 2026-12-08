/*
 * The corpus of GD5 for asahi GZ7b (hv/docs/plans/phase-asahi/GS1-GPU.md,
 * GZ7-REPORT.md S2): the vertex and fragment shaders of a one-colour
 * triangle, compiled the way Mesa's GL driver compiles them.
 *
 * This file is ours. It links against the static libraries of a Mesa build
 * at the pin of GW2 (mesa-26.3.1) and calls Mesa's functions; it copies none
 * of Mesa's code. It runs under Mesa's asahi drm-shim, so no GPU and no
 * device node of the host is opened.
 *
 * The GL driver (gallium/drivers/asahi/agx_state.c, read for facts) makes a
 * vertex shader of three parts: the API shader, whose attribute reads become
 * reads of registers (agx_nir_lower_vs_input_to_prolog) and whose outputs
 * become st_var (agx_nir_lower_uvs); the VS prolog of Mesa's library
 * (agx_nir_vs_prolog), which loads each attribute from memory through the
 * vertex buffer's base address in the uniforms; and the fast link of the two
 * (agx_fast_link), the prolog's code followed by the main part's. The main
 * part's preamble stays in the main part's binary: the USC words name it as
 * the pre-shader. A fragment shader is the same: the fragment prolog, the
 * API shader whose colour becomes an export (agx_nir_lower_fs_output_to_
 * epilog), and the epilog that writes the tile (agx_nir_fs_epilog).
 *
 * Every Mesa function of that path runs here, but two lowerings live in the
 * gallium driver, which this build does not link: agx_nir_lower_sysvals and
 * agx_nir_layout_uniforms. In their place the main part's system values are
 * uniforms at fixed halves after the prolog's (sysvals_as_uniforms), which is
 * the form those passes give them too: a uniform register that the USC words
 * fill from memory.
 *
 * Uniform halves of a vertex shader (one vertex buffer, nr_vbos 1):
 *    0-3    the vertex buffer's base address (AGX_ABI_VUNI_VBO_BASE)
 *    4-5    its clamp (unused without robustness)
 *    6-7    the first vertex, 8-9 the base instance, 10-11 the draw id
 *    ...    up to AGX_ABI_VUNI_COUNT_GL
 *    VS_CLIP_Z  the clip z coefficient of nir_lower_clip_halfz_dynamic
 *    VS_POINT_SIZE  the fixed point size the GL driver writes when the API
 *                   shader writes none (agx_nir_lower_point_size)
 *    VS_USER    two 32-bit floats of the "scaled" program, s and t
 *
 * Uniform halves of a fragment shader: 0-15 the ABI's (AGX_ABI_FUNI_COUNT),
 * then FS_COLOUR, the colour of the "uniform" program, four 32-bit floats.
 *
 * GZ9b adds a triangle of smooth colours, blended: the vertex shader
 * "pos2_colour" reads a position of two floats and a colour of four from
 * two vertex buffers (nr_vbos 2, so the halves after the first vertex move)
 * and writes the colour to VARYING_SLOT_VAR0, its one user varying, which
 * agx_nir_lower_uvs places after the point size; the fragment shader
 * "smooth_blend" writes that varying, interpolated smoothly, through an
 * epilog that blends it over the tile with GL's SRC_ALPHA,
 * ONE_MINUS_SRC_ALPHA. Their lines carry the UVS index of the varying and
 * the coefficient register bindings Mesa chose.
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
#include "asahi/lib/agx_abi.h"
#include "asahi/lib/agx_bo.h"
#include "asahi/lib/agx_device.h"
#include "asahi/lib/agx_linker.h"
#include "asahi/lib/agx_tilebuffer.h"
#include "asahi/lib/agx_uvs.h"
#include "compiler/glsl_types.h"
#include "compiler/nir/nir.h"
#include "compiler/nir/nir_builder.h"
#include "util/format/u_format.h"

/* The vertex buffers of the program being compiled: one, or two for the
 * program with a colour attribute (GZ9b). Each runs in its own child. */
static unsigned nr_vbos = 1;
#define VS_CLIP_Z (AGX_ABI_VUNI_COUNT_GL(nr_vbos, false))
#define VS_POINT_SIZE (VS_CLIP_Z + 2)
#define VS_USER (VS_POINT_SIZE + 2)
#define VS_UNIFORMS (VS_USER + 4)
#define FS_COLOUR (AGX_ABI_FUNI_COUNT)
#define FS_UNIFORMS (FS_COLOUR + 8)

static struct agx_device dev;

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
hex(FILE *out, const char *label, const uint8_t *code, size_t len)
{
   fprintf(out, "\"%s\":\"", label);
   for (size_t i = 0; i < len; ++i)
      fprintf(out, "%02x", code[i]);
   fprintf(out, "\"");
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

/* The system values the gallium driver lowers, as uniforms. */
static bool
sysvals_as_uniforms(nir_builder *b, nir_intrinsic_instr *intr, void *data)
{
   b->cursor = nir_before_instr(&intr->instr);
   nir_def *v;
   if (intr->intrinsic == nir_intrinsic_load_clip_z_coeff)
      v = nir_load_preamble(b, 1, intr->def.bit_size, .base = VS_CLIP_Z);
   else
      return false;
   nir_def_replace(&intr->def, v);
   return true;
}

/* An intrinsic the gallium driver would lower and this file does not. */
static bool
refuse_sysvals(nir_builder *b, nir_intrinsic_instr *intr, void *data)
{
   const nir_intrinsic_info *info = &nir_intrinsic_infos[intr->intrinsic];
   if (strncmp(info->name, "load_", 5) == 0 &&
       (strstr(info->name, "_agx") || strstr(info->name, "_poly")) &&
       intr->intrinsic != nir_intrinsic_load_exported_agx &&
       /* the tile read of a blending epilog: ld_tile, the chip's own */
       intr->intrinsic != nir_intrinsic_load_local_pixel_agx &&
       intr->intrinsic != nir_intrinsic_load_preamble) {
      fprintf(stderr, "a system value the oracle does not lower: %s\n",
              info->name);
      exit(3);
   }
   return false;
}

static void
compile_part(nir_shader *s, struct agx_shader_key *key,
             struct agx_shader_part *out)
{
   agx_compile_shader_nir(s, key, out);
}

/* The constants Mesa promoted to uniforms (agx_rodata): the USC words of the
 * GL driver push them from the binary into size_16 halves from base_uniform.
 * Only the main part has its own; a prolog or an epilog with constants would
 * need a second range, which the harness does not take. */
static void
rodata(FILE *out, const struct agx_shader_part *main,
       const struct agx_shader_part *prolog,
       const struct agx_shader_part *epilog)
{
   if (prolog->info.rodata.size_16 || (epilog && epilog->info.rodata.size_16)) {
      fprintf(stderr, "a prolog or an epilog has constants\n");
      exit(4);
   }
   fprintf(out, "\"rodata_base\":%u,", main->info.rodata.base_uniform);
   hex(out, "rodata", main->binary + main->info.rodata.offset,
       2 * main->info.rodata.size_16);
   fprintf(out, ",");
}

/* --- the vertex shader --- */

struct vs_program {
   const char *name;
   unsigned comps;
   enum pipe_format format;
   unsigned stride;
   /* A second vertex buffer of four floats, written to VAR0 (GZ9b). */
   bool colour;
};

static const struct vs_program vs_programs[] = {
   {"pos4", 4, PIPE_FORMAT_R32G32B32A32_FLOAT, 16},
   {"pos2", 2, PIPE_FORMAT_R32G32_FLOAT, 8},
   {"pos3_stride20", 3, PIPE_FORMAT_R32G32B32_FLOAT, 20},
   /* gl_Position = vec4(a_pos * (s * t), 0, 1): the product of two
    * uniforms is the same for every vertex, so Mesa computes it in the
    * preamble, the pre-shader of the USC words. */
   {"pos2_scaled", 2, PIPE_FORMAT_R32G32_FLOAT, 8},
   /* gl_Position = vec4(a_pos, 0, 1); v_colour = a_colour, interleaved in
    * one buffer of 24 bytes a vertex that the GL driver names twice. */
   {"pos2_colour", 2, PIPE_FORMAT_R32G32_FLOAT, 24, true},
   {NULL},
};

static void
compile_vs(FILE *out, const struct vs_program *p)
{
   /* in vecN a_pos; void main() { gl_Position = a_pos; } */
   nir_builder b = nir_builder_init_simple_shader(MESA_SHADER_VERTEX,
                                                  &agx_nir_options, "gz7b");
   nir_shader *s = b.shader;
   s->info.inputs_read |= BITFIELD64_BIT(VERT_ATTRIB_GENERIC0);
   nir_def *in = nir_load_input(&b, p->comps, 32, nir_imm_int(&b, 0),
                                .base = 0, .component = 0,
                                .dest_type = nir_type_float32,
                                .io_semantics.location = VERT_ATTRIB_GENERIC0,
                                .io_semantics.num_slots = 1);
   if (p->colour) {
      nr_vbos = 2;
      s->info.inputs_read |= BITFIELD64_BIT(VERT_ATTRIB_GENERIC1);
      nir_def *colour =
         nir_load_input(&b, 4, 32, nir_imm_int(&b, 0), .base = 1,
                        .component = 0, .dest_type = nir_type_float32,
                        .io_semantics.location = VERT_ATTRIB_GENERIC1,
                        .io_semantics.num_slots = 1);
      nir_store_output(&b, colour, nir_imm_int(&b, 0), .write_mask = 0xf,
                       .src_type = nir_type_float32,
                       .io_semantics.location = VARYING_SLOT_VAR0,
                       .io_semantics.num_slots = 1);
      s->info.outputs_written |= BITFIELD64_BIT(VARYING_SLOT_VAR0);
   }
   if (!strcmp(p->name, "pos2_scaled")) {
      nir_def *st = nir_fmul(&b, nir_load_preamble(&b, 1, 32, .base = VS_USER),
                             nir_load_preamble(&b, 1, 32, .base = VS_USER + 2));
      in = nir_fmul(&b, in, st);
   }
   nir_def *c[4];
   for (unsigned i = 0; i < 4; ++i)
      c[i] = i < p->comps ? nir_channel(&b, in, i)
                          : nir_imm_float(&b, i == 3 ? 1.0 : 0.0);
   nir_store_output(&b, nir_vec(&b, c, 4), nir_imm_int(&b, 0),
                    .write_mask = 0xf, .src_type = nir_type_float32,
                    .io_semantics.location = VARYING_SLOT_POS,
                    .io_semantics.num_slots = 1);
   s->info.outputs_written |= BITFIELD64_BIT(VARYING_SLOT_POS);

   agx_preprocess_nir(s);

   /* agx_compile_variant, a hardware vertex shader */
   BITSET_DECLARE(read, VERT_ATTRIB_MAX * 4) = {0};
   struct agx_unlinked_uvs_layout uvs = {0};
   NIR_PASS(_, s, agx_nir_gather_vs_inputs, read);
   NIR_PASS(_, s, agx_nir_lower_vs_input_to_prolog);
   /* agx_nir_lower_point_size of the gallium driver, for a shader that
    * writes no point size: a write of the fixed size is appended.
    */
   {
      nir_builder e =
         nir_builder_at(nir_after_impl(nir_shader_get_entrypoint(s)));
      nir_store_output(&e, nir_load_preamble(&e, 1, 32, .base = VS_POINT_SIZE),
                       nir_imm_int(&e, 0),
                       .io_semantics.location = VARYING_SLOT_PSIZ,
                       .io_semantics.num_slots = 1,
                       .write_mask = nir_component_mask(1),
                       .src_type = nir_type_float32);
      s->info.outputs_written |= VARYING_BIT_PSIZ;
   }
   NIR_PASS(_, s, nir_lower_clip_halfz_dynamic);
   NIR_PASS(_, s, nir_lower_io_to_scalar, nir_var_shader_out, NULL, NULL);
   NIR_PASS(_, s, agx_nir_lower_cull_distance_vs);
   NIR_PASS(_, s, agx_nir_lower_uvs, &uvs);
   NIR_PASS(_, s, agx_nir_lower_multisampled_image_store);
   /* agx_compile_nir: terminal, not secondary */
   NIR_PASS(_, s, nir_shader_intrinsics_pass, sysvals_as_uniforms,
            nir_metadata_control_flow, NULL);
   NIR_PASS(_, s, nir_shader_intrinsics_pass, refuse_sysvals,
            nir_metadata_all, NULL);
   struct agx_shader_key key = {
      .dev = agx_gather_device_key(&dev),
      .has_scratch = true,
      .promote_constants = true,
      .reserved_preamble = VS_UNIFORMS,
   };
   struct agx_shader_part main = {0};
   compile_part(s, &key, &main);

   /* asahi_fast_link: the VS prolog of the vertex elements */
   struct agx_vs_prolog_key pk = {.hw = true};
   pk.attribs[0] = (struct agx_velem_key){
      .stride = p->stride,
      .format = p->format,
   };
   if (p->colour)
      pk.attribs[1] = (struct agx_velem_key){
         .stride = p->stride,
         .format = PIPE_FORMAT_R32G32B32A32_FLOAT,
      };
   if (pk.attribs[0].format != p->format) {
      fprintf(stderr, "the format does not fit the key\n");
      exit(3);
   }
   BITSET_COPY(pk.component_mask, read);
   pk.robustness.level = AGX_ROBUSTNESS_DISABLED;
   nir_builder pb = nir_builder_init_simple_shader(
      MESA_SHADER_COMPUTE, &agx_nir_options, "AGX meta shader");
   agx_nir_vs_prolog(&pb, &pk);
   struct agx_shader_key prolog_key = {
      .dev = agx_gather_device_key(&dev),
      .promote_constants = true,
      .no_stop = true,
      .secondary = true,
   };
   struct agx_shader_part prolog = {0};
   compile_part(pb.shader, &prolog_key, &prolog);

   struct agx_linked_shader linked = {0};
   agx_fast_link(&linked, &dev, false, &main, &prolog, NULL, 0);
   size_t linked_size = prolog.info.main_size + main.info.main_size;
   const uint8_t *code = agx_bo_map(linked.bo);

   fprintf(out, "{\"kind\":\"tri\",\"stage\":\"vertex\",\"name\":\"%s\","
                "\"format\":\"%s\",\"comps\":%u,\"stride\":%u,",
           p->name, util_format_short_name(p->format), p->comps, p->stride);
   fprintf(out,
           "\"vbo_base\":%u,\"first_vertex\":%u,\"clip_z\":%u,\"point_size\":%u,\"user\":%u,"
           "\"uniforms\":%u,\"push_count\":%u,\"nr_gprs\":%u,"
           "\"prolog_size\":%u,\"uvs_size\":%u,",
           AGX_ABI_VUNI_VBO_BASE(0), AGX_ABI_VUNI_FIRST_VERTEX(nr_vbos),
           VS_CLIP_Z, VS_POINT_SIZE, VS_USER, VS_UNIFORMS, main.info.push_count,
           MAX2(main.info.nr_gprs, prolog.info.nr_gprs), prolog.info.main_size,
           uvs.size);
   if (p->colour)
      fprintf(out,
              "\"nr_vbos\":%u,\"colour_vbo_base\":%u,\"clamp\":[%u,%u],"
              "\"uvs_varyings\":%u,",
              nr_vbos, AGX_ABI_VUNI_VBO_BASE(1),
              AGX_ABI_VUNI_VBO_CLAMP(nr_vbos, 0),
              AGX_ABI_VUNI_VBO_CLAMP(nr_vbos, 1),
              uvs.group_offs[UVS_VARYINGS]);
   rodata(out, &main, &prolog, NULL);
   hex(out, "code", code, linked_size);
   fprintf(out, ",");
   disasm(out, "main_disasm", code, linked_size);
   fprintf(out, ",\"has_preamble\":%s",
           main.info.has_preamble ? "true" : "false");
   if (main.info.has_preamble) {
      unsigned end = main.info.preamble_offset > main.info.main_offset
                        ? main.info.binary_size
                        : main.info.main_offset;
      fprintf(out, ",");
      hex(out, "preamble", main.binary + main.info.preamble_offset,
          end - main.info.preamble_offset);
      fprintf(out, ",");
      disasm(out, "preamble_disasm", main.binary + main.info.preamble_offset,
             end - main.info.preamble_offset);
   }
   fprintf(out, "}\n");
}

/* --- the fragment shader --- */

struct fs_program {
   const char *name;
   enum pipe_format format;
   /* The colour is VAR0, blended over the tile (GZ9b). */
   bool blend;
   /* The samples of the tile; with more than one the colour is VAR0 at
    * the sample, so the shader runs per sample in the loop of the fast
    * link (GZ9d). */
   unsigned samples;
};

static const struct fs_program fs_programs[] = {
   {"constant", PIPE_FORMAT_R8G8B8A8_UNORM},
   {"uniform", PIPE_FORMAT_R8G8B8A8_UNORM},
   {"uniform_bgra8", PIPE_FORMAT_B8G8R8A8_UNORM},
   {"smooth_blend", PIPE_FORMAT_R8G8B8A8_UNORM, true},
   {"sample_blend", PIPE_FORMAT_R8G8B8A8_UNORM, true, 4},
   {NULL},
};

static void
compile_fs(FILE *out, const struct fs_program *p)
{
   /* gl_FragColor = vec4(0.25, 0.5, 0.75, 1.0), or = u_colour */
   nir_builder b = nir_builder_init_simple_shader(MESA_SHADER_FRAGMENT,
                                                  &agx_nir_options, "gz7b");
   nir_shader *s = b.shader;
   s->info.fs.untyped_color_outputs = true;
   nir_def *colour;
   unsigned samples = p->samples ? p->samples : 1;
   if (p->blend) {
      s->info.inputs_read |= BITFIELD64_BIT(VARYING_SLOT_VAR0);
      colour = nir_load_interpolated_input(
         &b, 4, 32,
         samples > 1
            ? nir_load_barycentric_sample(&b, 32,
                                          .interp_mode = INTERP_MODE_SMOOTH)
            : nir_load_barycentric_pixel(&b, 32,
                                         .interp_mode = INTERP_MODE_SMOOTH),
         nir_imm_int(&b, 0), .component = 0, .dest_type = nir_type_float32,
         .io_semantics.location = VARYING_SLOT_VAR0,
         .io_semantics.num_slots = 1);
   } else if (!strcmp(p->name, "constant"))
      colour = nir_imm_vec4(&b, 0.25, 0.5, 0.75, 1.0);
   else
      colour = nir_load_preamble(&b, 4, 32, .base = FS_COLOUR);
   nir_store_output(&b, colour, nir_imm_int(&b, 0), .write_mask = 0xf,
                    .src_type = nir_type_float32,
                    .io_semantics.location = FRAG_RESULT_DATA0,
                    .io_semantics.num_slots = 1);
   s->info.outputs_written |= BITFIELD64_BIT(FRAG_RESULT_DATA0);

   agx_preprocess_nir(s);
   /* A sample-qualified input makes GLSL's front end run the shader per
    * sample; the lowered input here carries no variable to say it. */
   if (samples > 1)
      s->info.fs.uses_sample_shading = true;
   /* agx_create_shader_state: the sample intrinsics, sample shading on */
   NIR_PASS(_, s, agx_nir_lower_sample_intrinsics, true);

   /* agx_compile_variant, a fragment shader with no framebuffer fetch */
   struct agx_fs_epilog_link_info link = {0};
   NIR_PASS(_, s, agx_nir_lower_discard_zs_emit);
   NIR_PASS(_, s, agx_nir_lower_fs_output_to_epilog, &link);
   if (s->info.fs.uses_sample_shading) {
      /* the sample mask of the loop kept in its register for the epilog */
      nir_builder e =
         nir_builder_at(nir_after_impl(nir_shader_get_entrypoint(s)));
      nir_export_agx(
         &e, nir_load_exported_agx(&e, 1, 16, .base = AGX_ABI_FIN_SAMPLE_MASK),
         .base = AGX_ABI_FOUT_SAMPLE_MASK);
      NIR_PASS(_, s, agx_nir_lower_to_per_sample);
   }
   NIR_PASS(_, s, agx_nir_lower_sample_mask);
   NIR_PASS(_, s, agx_nir_lower_fs_active_samples_to_register);
   NIR_PASS(_, s, agx_nir_lower_multisampled_image_store);
   /* agx_compile_nir: not terminal, not secondary */
   NIR_PASS(_, s, agx_nir_lower_interpolation);
   NIR_PASS(_, s, nir_shader_intrinsics_pass, refuse_sysvals,
            nir_metadata_all, NULL);
   struct agx_shader_key key = {
      .dev = agx_gather_device_key(&dev),
      .has_scratch = true,
      .promote_constants = true,
      .no_stop = true,
      .reserved_preamble = FS_UNIFORMS,
      /* the GL driver's dynamic sample shading */
      .fs.inside_sample_loop = s->info.fs.uses_sample_shading,
   };
   struct agx_shader_part main = {0};
   compile_part(s, &key, &main);
   link.rt_spill_base = 0;

   /* asahi_fast_link: the prolog and the epilog of the draw's state */
   /* One sample, no statistics, no stipple, no cull distance: the GL
    * driver's api_sample_mask is then 0xff, every sample. */
   struct agx_fs_prolog_key pk = {.api_sample_mask = 0xff};
   nir_builder pb = nir_builder_init_simple_shader(
      MESA_SHADER_COMPUTE, &agx_nir_options, "AGX meta shader");
   agx_nir_fs_prolog(&pb, &pk);
   NIR_PASS(_, pb.shader, nir_shader_intrinsics_pass, refuse_sysvals,
            nir_metadata_all, NULL);
   struct agx_shader_key prolog_key = {
      .dev = agx_gather_device_key(&dev),
      .promote_constants = true,
      .no_stop = true,
      .secondary = true,
   };
   struct agx_shader_part prolog = {0};
   compile_part(pb.shader, &prolog_key, &prolog);

   struct agx_fs_epilog_key ek = {
      .link = link,
      .nr_samples = samples,
   };
   for (unsigned rt = 0; rt < 8; ++rt) {
      /* A single colour buffer, GL's default blend state: no blending
       * and every channel written, for every target. */
      ek.remap[rt] = link.broadcast_rt0 ? 0 : rt;
      ek.rt_formats[rt] = rt == 0 ? p->format : PIPE_FORMAT_NONE;
      ek.blend.rt[rt].colormask = 0xf;
      if (p->blend && rt == 0)
         ek.blend.rt[rt].mode = agx_pack_blend_standard(
            PIPE_BLEND_ADD, PIPE_BLENDFACTOR_SRC_ALPHA,
            PIPE_BLENDFACTOR_INV_SRC_ALPHA, PIPE_BLEND_ADD,
            PIPE_BLENDFACTOR_SRC_ALPHA, PIPE_BLENDFACTOR_INV_SRC_ALPHA);
      else
         ek.blend.rt[rt].mode = agx_pack_blend_standard(
            PIPE_BLEND_ADD, PIPE_BLENDFACTOR_ONE, PIPE_BLENDFACTOR_ZERO,
            PIPE_BLEND_ADD, PIPE_BLENDFACTOR_ONE, PIPE_BLENDFACTOR_ZERO);
   }
   nir_builder eb = nir_builder_init_simple_shader(
      MESA_SHADER_COMPUTE, &agx_nir_options, "AGX meta shader");
   agx_nir_fs_epilog(&eb, &ek);
   agx_preprocess_nir(eb.shader);
   NIR_PASS(_, eb.shader, agx_nir_lower_texture);
   NIR_PASS(_, eb.shader, agx_nir_lower_multisampled_image_store);
   NIR_PASS(_, eb.shader, nir_shader_intrinsics_pass, refuse_sysvals,
            nir_metadata_all, NULL);
   /* agx_build_meta_shader_internal: an epilog that runs per sample is
    * not terminal, the loop's footer stops, and it is compiled for the
    * inside of the loop */
   struct agx_shader_key epilog_key = {
      .dev = agx_gather_device_key(&dev),
      .promote_constants = true,
      .secondary = true,
      .no_stop = eb.shader->info.fs.uses_sample_shading,
      /* agx_compile_nir: inside the loop r0l is the loop's */
      .fs.inside_sample_loop = eb.shader->info.fs.uses_sample_shading,
   };
   struct agx_shader_part epilog = {0};
   compile_part(eb.shader, &epilog_key, &epilog);

   struct agx_linked_shader linked = {0};
   /* asahi's nr_samples_shaded: the samples when the epilog key says the
    * shader runs per sample */
   unsigned shaded = link.sample_shading ? samples : 0;
   agx_fast_link(&linked, &dev, true, &main, &prolog, &epilog, shaded);
   size_t linked_size =
      prolog.info.main_size + main.info.main_size + epilog.info.main_size;
   /* the loop's header and its footer (agx_linker.c) */
   if (shaded > 1)
      linked_size += 8 + 44;
   const uint8_t *code = agx_bo_map(linked.bo);

   enum pipe_format format = p->format;
   struct agx_tilebuffer_layout tib =
      agx_build_tilebuffer_layout(&format, 1, samples, false);

   fprintf(out, "{\"kind\":\"tri\",\"stage\":\"fragment\",\"name\":\"%s\","
                "\"format\":\"%s\",",
           p->name, util_format_short_name(p->format));
   if (samples > 1)
      fprintf(out, "\"samples\":%u,\"samples_shaded\":%u,", samples, shaded);
   fprintf(out,
           "\"colour\":%u,\"uniforms\":%u,\"tib_offset\":%u,"
           "\"push_count\":%u,\"nr_gprs\":%u,\"nr_cf\":%u,",
           FS_COLOUR, FS_UNIFORMS, agx_tilebuffer_offset_B(&tib, 0),
           MAX2(main.info.push_count, epilog.info.push_count),
           MAX3(main.info.nr_gprs, prolog.info.nr_gprs, epilog.info.nr_gprs),
           main.info.varyings.fs.nr_cf);
   const struct agx_varyings_fs *vf = &main.info.varyings.fs;
   if (vf->nr_bindings) {
      fprintf(out, "\"reads_z\":%s,\"cf\":[", vf->reads_z ? "true" : "false");
      for (unsigned i = 0; i < vf->nr_bindings; ++i) {
         const struct agx_cf_binding *c = &vf->bindings[i];
         fprintf(out,
                 "%s{\"cf_base\":%u,\"slot\":%u,\"offset\":%u,\"count\":%u,"
                 "\"smooth\":%s,\"perspective\":%s}",
                 i ? "," : "", c->cf_base, (unsigned)c->slot, c->offset,
                 c->count, c->smooth ? "true" : "false",
                 c->perspective ? "true" : "false");
      }
      fprintf(out, "],");
   }
   rodata(out, &main, &prolog, &epilog);
   hex(out, "code", code, linked_size);
   fprintf(out, ",");
   disasm(out, "main_disasm", code, linked_size);
   fprintf(out, ",\"has_preamble\":%s",
           main.info.has_preamble ? "true" : "false");
   if (main.info.has_preamble) {
      unsigned end = main.info.preamble_offset > main.info.main_offset
                        ? main.info.binary_size
                        : main.info.main_offset;
      fprintf(out, ",");
      hex(out, "preamble", main.binary + main.info.preamble_offset,
          end - main.info.preamble_offset);
      fprintf(out, ",");
      disasm(out, "preamble_disasm", main.binary + main.info.preamble_offset,
             end - main.info.preamble_offset);
   }
   fprintf(out, ",\"epilog_has_preamble\":%s}\n",
           epilog.info.has_preamble ? "true" : "false");
}

/* One program in a child: its line, or nothing and a note on stderr. */
static unsigned ok, refused;

static void
run(const char *name, void (*fn)(FILE *, const void *), const void *p)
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
      fn(fp, p);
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
      fprintf(stderr, "refused by Mesa's compiler: %s\n", name);
      refused++;
   }
   free(text);
}

static void
vs(FILE *fp, const void *p)
{
   compile_vs(fp, p);
}

static void
fs(FILE *fp, const void *p)
{
   compile_fs(fp, p);
}

int
main(void)
{
   /* drm-shim answers this open; no device of the host is touched. */
   int fd = open("/dev/dri/renderD128", O_RDWR | O_CLOEXEC);
   if (fd < 0) {
      perror("open (is the asahi drm-shim preloaded?)");
      return 1;
   }
   memset(&dev, 0, sizeof(dev));
   dev.fd = fd;
   if (!agx_open_device(NULL, &dev)) {
      fprintf(stderr, "agx_open_device failed\n");
      return 1;
   }
   glsl_type_singleton_init_or_ref();

   for (const struct vs_program *p = vs_programs; p->name; ++p)
      run(p->name, vs, p);
   for (const struct fs_program *p = fs_programs; p->name; ++p)
      run(p->name, fs, p);

   agx_close_device(&dev);
   fprintf(stderr, "programs: %u, refused: %u\n", ok, refused);
   return 0;
}
