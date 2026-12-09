/*
 * The compute corpus of GD16 for asahi GZ14b (hv/docs/plans/phase-asahi/
 * GS1-GPU.md): compute kernels written in GLSL, compiled to SPIR-V by
 * glslang, and that SPIR-V compiled by Mesa's own AGX compiler through
 * spirv_to_nir. The harness of the translator (tests/cs.rs) runs both: the
 * SPIR-V as it is, and the AGX code through the translator, and compares
 * the memory the two leave.
 *
 * This file is ours. It links against the static libraries of a Mesa build
 * at the pin of GW2 (mesa-26.3.1) and calls Mesa's functions; it copies none
 * of Mesa's code. It runs under Mesa's asahi drm-shim, so no GPU and no
 * device node of the host is opened.
 *
 *    cs <name> <file.comp> <file.spv> ...
 *
 * prints one line for each kernel: its name, the GLSL text, the SPIR-V
 * words, the local size, and the AGX code with its offsets and Mesa's
 * disassembly. A kernel Mesa does not take is reported on stderr and the
 * corpus goes on (each is compiled in a child process).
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
#include "compiler/glsl_types.h"
#include "compiler/nir/nir.h"
#include "compiler/nir/nir_builder.h"
#include "compiler/spirv/nir_spirv.h"

static void
json_string(FILE *fp, const char *s, size_t n)
{
   fputc('"', fp);
   for (size_t i = 0; i < n; ++i) {
      char c = s[i];
      if (c == '"' || c == '\\')
         fprintf(fp, "\\%c", c);
      else if (c == '\n')
         fprintf(fp, "\\n");
      else if (c == '\t')
         fprintf(fp, "\\t");
      else if ((unsigned char)c < 0x20)
         fprintf(fp, "\\u%04x", c);
      else
         fputc(c, fp);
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
   json_string(out, text ? text : "", text ? strlen(text) : 0);
   free(text);
}

static char *
slurp(const char *path, size_t *len)
{
   FILE *fp = fopen(path, "rb");
   if (!fp) {
      perror(path);
      exit(1);
   }
   fseek(fp, 0, SEEK_END);
   long n = ftell(fp);
   fseek(fp, 0, SEEK_SET);
   char *buf = malloc(n + 1);
   if (fread(buf, 1, n, fp) != (size_t)n)
      exit(1);
   buf[n] = 0;
   fclose(fp);
   *len = n;
   return buf;
}

/* A GL dispatch has no base group: the base ids that the Vulkan
 * environment of spirv_to_nir asks for are zero.
 */
static bool
zero_bases(nir_builder *b, nir_intrinsic_instr *intr, void *data)
{
   if (intr->intrinsic != nir_intrinsic_load_base_global_invocation_id &&
       intr->intrinsic != nir_intrinsic_load_base_workgroup_id)
      return false;
   b->cursor = nir_before_instr(&intr->instr);
   nir_def_replace(&intr->def, nir_imm_zero(b, intr->def.num_components,
                                            intr->def.bit_size));
   return true;
}

/* GZ16: the images of a kernel bound as the GL driver binds them
 * (gallium/drivers/asahi, agx_nir_lower_bindings and agx_upload_textures,
 * read for facts): image `binding` is a pair of descriptors after the
 * kernel's textures, of which there are none here, the texture descriptor
 * at state slot 2 * binding for loads and the PBE descriptor after it for
 * stores. The image's deref becomes that slot as an immediate, as the
 * driver writes it when the index is constant.
 *
 * GZ16b: an image atomic always crawls its descriptor
 * (agx_nir_needs_texture_crawl), so the driver makes it bindless: its
 * handle is the byte offset of its PBE descriptor in the stage's texture
 * table, 24 bytes a slot, from the table's 64-bit address in a uniform
 * (agx_nir_lower_sysvals, load_texture_handle). Here that uniform is u0
 * to u3, reserved ahead of the compiler's own (HEAP_UNIFORM).
 *
 * GZ16e: a multisampled store, and the size and sample count its bounds
 * check reads, are bindless the same way: the store through the PBE
 * descriptor, the two queries through the texture descriptor before it.
 */
#define HEAP_UNIFORM 0
#define HEAP_HALVES  4
#define DESC_STRIDE  24

static bool
bind_images(nir_builder *b, nir_intrinsic_instr *intr, void *data)
{
   bool *heap = data;
   bool store, crawl = false;
   switch (intr->intrinsic) {
   case nir_intrinsic_image_deref_load:
      store = false;
      break;
   /* GZ16e: the size and the sample count that the bounds check of a
    * multisampled store asks (agx_nir_lower_texture_early) crawl the
    * texture descriptor, so they are bindless too
    * (agx_nir_needs_texture_crawl).
    */
   case nir_intrinsic_image_deref_size:
   case nir_intrinsic_image_deref_samples:
      store = false;
      crawl = true;
      break;
   case nir_intrinsic_image_deref_store:
      store = true;
      /* GZ16e: a multisampled store crawls the PBE descriptor's sideband
       * for the texel's index (agx_nir_lower_multisampled_image_store).
       */
      crawl = nir_intrinsic_image_dim(intr) == GLSL_SAMPLER_DIM_MS;
      break;
   case nir_intrinsic_image_deref_atomic:
   case nir_intrinsic_image_deref_atomic_swap:
      store = true;
      crawl = true;
      break;
   default:
      return false;
   }
   nir_deref_instr *deref = nir_src_as_deref(intr->src[0]);
   nir_variable *var = nir_deref_instr_get_variable(deref);
   unsigned slot = var->data.binding * 2 + (store ? 1 : 0);
   b->cursor = nir_before_instr(&intr->instr);
   if (crawl) {
      nir_def *handle = nir_bindless_image_agx(
         b, nir_imm_int(b, slot * DESC_STRIDE), .desc_set = HEAP_UNIFORM);
      nir_rewrite_image_intrinsic(intr, handle,
                                  nir_image_intrinsic_type_bindless);
      *heap = true;
   } else {
      nir_rewrite_image_intrinsic(intr, nir_imm_intN_t(b, slot, 16), false);
   }
   return true;
}

/* The size and alignment of a variable of local memory, as Mesa's Vulkan
 * driver lays it out (hk_shader.c): a boolean takes 4 bytes.
 */
static void
shared_var_info(const struct glsl_type *type, unsigned *size, unsigned *align)
{
   unsigned comp_size =
      glsl_type_is_boolean(type) ? 4 : glsl_get_bit_size(type) / 8;
   *size = comp_size * glsl_get_vector_elements(type);
   *align = comp_size;
}

/* The kernel through Mesa's passes in the order of its Vulkan driver's
 * (hk_shader.c), for what a kernel without descriptors needs: buffers by
 * address (buffer_reference), the system values of a compute shader, then
 * Mesa's own preprocessing and the compiler.
 */
static void
compile(FILE *out, const char *name, const char *glsl, size_t glsl_len,
        const uint32_t *words, size_t nwords)
{
   struct spirv_to_nir_options spirv_options = {
      .environment = NIR_SPIRV_VULKAN,
      .phys_ssbo_addr_format = nir_address_format_64bit_global,
      .ssbo_addr_format = nir_address_format_64bit_global_32bit_offset,
      .ubo_addr_format = nir_address_format_64bit_global_32bit_offset,
      .shared_addr_format = nir_address_format_32bit_offset,
   };
   nir_shader *s = spirv_to_nir(words, nwords, NULL, MESA_SHADER_COMPUTE,
                                "main", &spirv_options, &agx_nir_options);
   s->info.internal = false;

   NIR_PASS(_, s, nir_lower_global_vars_to_local);
   bool progress;
   do {
      progress = false;
      NIR_PASS(progress, s, nir_lower_vars_to_ssa);
      NIR_PASS(progress, s, nir_opt_copy_prop);
      NIR_PASS(progress, s, nir_opt_dce);
      NIR_PASS(progress, s, nir_opt_constant_folding);
   } while (progress);
   /* GZ16e: the early texture lowering the GL driver runs before it binds
    * its images (agx_state.c, agx_shader_initialize): the bounds check of a
    * multisampled store, which sends a texel out of bounds to the
    * coordinate 0xFFF0. A kernel without one is unchanged by it.
    */
   NIR_PASS(_, s, agx_nir_lower_texture_early, false);
   bool heap = false;
   NIR_PASS(_, s, nir_shader_intrinsics_pass, bind_images,
            nir_metadata_control_flow, &heap);
   NIR_PASS(_, s, nir_opt_dce);
   NIR_PASS(_, s, nir_lower_system_values);
   NIR_PASS(_, s, nir_lower_compute_system_values, NULL);
   NIR_PASS(_, s, nir_shader_intrinsics_pass, zero_bases,
            nir_metadata_control_flow, NULL);
   nir_shader_gather_info(s, nir_shader_get_entrypoint(s));
   NIR_PASS(_, s, nir_lower_explicit_io, nir_var_mem_global,
            nir_address_format_64bit_global);
   /* GZ15: local memory as byte offsets from 0, as hk_shader.c lowers it. */
   NIR_PASS(_, s, nir_lower_vars_to_explicit_types, nir_var_mem_shared,
            shared_var_info);
   NIR_PASS(_, s, nir_lower_explicit_io, nir_var_mem_shared,
            nir_address_format_32bit_offset);
   /* The texture and image lowering the GL driver runs ahead of Mesa's
    * preprocessing (agx_state.c, agx_shader_initialize); a kernel without
    * images is unchanged by it.
    */
   NIR_PASS(_, s, agx_nir_lower_texture);
   agx_preprocess_nir(s);
   /* GZ16e: a multisampled store as the GL driver compiles a variant
    * (agx_state.c, agx_compile_variant): the texel's index from the PBE
    * descriptor's sideband, and a store into the linear 2D image 16,384
    * texels wide that the driver binds for it (agx_batch_upload_pbe).
    */
   NIR_PASS(_, s, agx_nir_lower_multisampled_image_store);

   /* GZ15: an atomic is packed for one GPU: the M1's G13G needs no cluster
    * coherency bit (agx_pack.c).
    */
   struct agx_shader_key key = {.dev.needs_g13x_coherency = U_TRISTATE_NO};
   /* GZ16b: the texture table's address, which a kernel without a bindless
    * image does not reserve, so the kernels of GZ14b to GZ17 are unchanged.
    */
   if (heap)
      key.reserved_preamble = HEAP_HALVES;
   struct agx_shader_part bin;
   agx_compile_shader_nir(s, &key, &bin);
   const uint8_t *code = bin.binary;
   unsigned size = bin.info.binary_size;

   fprintf(out, "{\"name\":\"%s\",\"local\":[%u,%u,%u],", name,
           s->info.workgroup_size[0], s->info.workgroup_size[1],
           s->info.workgroup_size[2]);
   fprintf(out, "\"glsl\":");
   json_string(out, glsl, glsl_len);
   fprintf(out, ",\"spirv\":\"");
   for (size_t i = 0; i < nwords; ++i)
      fprintf(out, "%08x", words[i]);
   fprintf(out, "\",");
   fprintf(out,
           "\"push_count\":%u,\"nr_gprs\":%u,\"has_preamble\":%s,"
           "\"preamble_offset\":%u,\"main_offset\":%u,\"binary_size\":%u,"
           "\"rodata_size\":%u,\"local_bytes\":%u,",
           bin.info.push_count, bin.info.nr_gprs,
           bin.info.has_preamble ? "true" : "false", bin.info.preamble_offset,
           bin.info.main_offset, size, bin.info.rodata.size_16,
           bin.info.local_size);
   /* GZ16b: only a kernel with a bindless image names its heap uniform. */
   if (heap)
      fprintf(out, "\"heap_uniform\":%u,", HEAP_UNIFORM);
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

static unsigned ok, refused;

static void
run(const char *name, const char *comp, const char *spv)
{
   size_t glsl_len, spv_len;
   char *glsl = slurp(comp, &glsl_len);
   char *spirv = slurp(spv, &spv_len);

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
      compile(fp, name, glsl, glsl_len, (const uint32_t *)spirv, spv_len / 4);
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
   free(glsl);
   free(spirv);
}

int
main(int argc, char **argv)
{
   int fd = open("/dev/dri/renderD128", O_RDWR | O_CLOEXEC);
   if (fd < 0) {
      perror("open (is the asahi drm-shim preloaded?)");
      return 1;
   }
   close(fd);
   glsl_type_singleton_init_or_ref();

   if ((argc - 1) % 3 != 0) {
      fprintf(stderr, "usage: %s (<name> <file.comp> <file.spv>)...\n",
              argv[0]);
      return 2;
   }
   for (int i = 1; i + 2 < argc; i += 3)
      run(argv[i], argv[i + 1], argv[i + 2]);

   fprintf(stderr, "kernels: %u, refused: %u\n", ok, refused);
   return 0;
}
