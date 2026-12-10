/*
 * The corpus of GD5 for asahi GZ6 (hv/docs/plans/phase-asahi/GS1-GPU.md):
 * the background and end-of-tile programs of every render target format
 * that Mesa's GL driver makes, compiled by Mesa's own AGX compiler.
 *
 * This file is ours. It links against the static libraries of a Mesa build
 * at the pin of GW2 (mesa-26.3.1) and calls Mesa's functions; it copies none
 * of Mesa's code. It runs under Mesa's asahi drm-shim, so no GPU and no
 * device node of the host is opened: the shim answers the device calls.
 *
 * Each program is one JSON line on stdout: the key, the facts of the
 * compiled shader, its machine code in hex and Mesa's disassembly of it.
 * agx-oracle.sh runs it and writes the result into the repo.
 *
 * With --layered (GZ26b2b) it prints the programs of a layered render pass
 * instead, of 1, 2 and 4 samples (GZ26b2d), as the Vulkan driver makes them when the render
 * has more than one layer (hk_cmd_draw.c, key.tib.layered): the load reads
 * the layer of the tile from the special register of the layer, and the
 * store writes into that layer of the array image. Each key then carries
 * "layered":true.
 */

#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#include "asahi/isa/disasm.h"
#include "asahi/layout/layout.h"
#include "asahi/lib/agx_bg_eot.h"
#include "asahi/lib/agx_bo.h"
#include "asahi/lib/agx_device.h"
#include "asahi/lib/agx_tilebuffer.h"
#include "util/format/u_format.h"

/* The render target predicate of the Gallium driver (agx_pipe.c,
 * agx_is_format_supported with PIPE_BIND_RENDER_TARGET, target 2D), written
 * again from what it says.
 */
static bool
is_render_target_format(enum pipe_format f)
{
   const struct util_format_description *desc = util_format_description(f);
   if (!desc || util_format_is_depth_or_stencil(f))
      return false;

   if (!ail_is_valid_pixel_format(f))
      return false;

   struct ail_pixel_format_entry ent = ail_pixel_format[f];
   if (ent.channels == AGX_CHANNELS_R32G32B32_EMULATED ||
       util_format_is_luminance(f) || util_format_is_alpha(f) ||
       util_format_is_luminance_alpha(f) || util_format_is_intensity(f))
      return false;

   return ent.renderable && f != PIPE_FORMAT_R9G9B9E5_FLOAT;
}

static void
json_string(const char *s)
{
   putchar('"');
   for (; *s; ++s) {
      if (*s == '"' || *s == '\\')
         printf("\\%c", *s);
      else if (*s == '\n')
         printf("\\n");
      else if (*s == '\t')
         printf("\\t");
      else if ((unsigned char)*s < 0x20)
         printf("\\u%04x", *s);
      else
         putchar(*s);
   }
   putchar('"');
}

static void
disasm(const char *label, const uint8_t *code, size_t len)
{
   char *text = NULL;
   size_t size = 0;
   FILE *fp = open_memstream(&text, &size);
   bool errors = agx2_disassemble((uint8_t *)code, len, fp);
   fclose(fp);
   printf("\"%s_errors\":%s,\"%s\":", label, errors ? "true" : "false",
          label);
   json_string(text ? text : "");
   free(text);
}

static const char *
op_name(enum agx_bg_eot_op op)
{
   switch (op) {
   case AGX_BG_CLEAR:
      return "clear";
   case AGX_BG_LOAD:
      return "load";
   case AGX_EOT_STORE:
      return "store";
   default:
      return "none";
   }
}

static unsigned count;

static void
emit(struct agx_bg_eot_cache *cache, enum pipe_format format,
     enum agx_bg_eot_op op, unsigned samples, bool layered)
{
   struct agx_bg_eot_key key;
   memset(&key, 0, sizeof(key));
   key.tib = agx_build_tilebuffer_layout(&format, 1, samples, layered);
   key.op[0] = op;
   /* The Gallium driver reserves the clear colour's eight uniform halves
    * at 4 + 8 * rt (agx_state.c), and nothing for a load or a store.
    */
   key.reserved_preamble = op == AGX_BG_CLEAR ? 4 + 8 : 0;

   if (op == AGX_EOT_STORE && key.tib.spilled[0])
      return;

   struct agx_bg_eot_shader *sh = agx_get_bg_eot_shader(cache, &key);
   const uint8_t *map = agx_bo_map(sh->bo);
   const uint8_t *code = map + (sh->ptr - sh->bo->va->addr);
   unsigned size = sh->info.binary_size;

   printf("{\"format\":\"%s\",\"op\":\"%s\",\"samples\":%u,",
          util_format_short_name(format), op_name(op), samples);
   if (layered)
      printf("\"layered\":true,");
   printf("\"physical_format\":\"%s\",\"tib_offset\":%u,\"sample_size\":%u,"
          "\"spilled\":%s,",
          util_format_short_name(agx_tilebuffer_physical_format(&key.tib, 0)),
          key.tib.spilled[0] ? 0 : agx_tilebuffer_offset_B(&key.tib, 0),
          key.tib.sample_size_B, key.tib.spilled[0] ? "true" : "false");
   printf("\"reserved_preamble\":%u,\"push_count\":%u,\"nr_gprs\":%u,"
          "\"nr_preamble_gprs\":%u,\"has_preamble\":%s,"
          "\"preamble_offset\":%u,\"main_offset\":%u,\"main_size\":%u,"
          "\"binary_size\":%u,\"rodata_size\":%u,",
          key.reserved_preamble, sh->info.push_count, sh->info.nr_gprs,
          sh->info.nr_preamble_gprs, sh->info.has_preamble ? "true" : "false",
          sh->info.preamble_offset, sh->info.main_offset, sh->info.main_size,
          size, sh->info.rodata.size_16);
   printf("\"code\":\"");
   for (unsigned i = 0; i < size; ++i)
      printf("%02x", code[i]);
   printf("\",");
   /* Mesa's disassembler stops at the first trap, which pads the preamble
    * out to the main program, so each part is disassembled on its own.
    */
   if (sh->info.has_preamble) {
      disasm("preamble_disasm", code + sh->info.preamble_offset,
             sh->info.main_offset - sh->info.preamble_offset);
      printf(",");
   }
   disasm("main_disasm", code + sh->info.main_offset,
          size - sh->info.main_offset);
   printf("}\n");
   count++;
}

int
main(int argc, char **argv)
{
   bool layered = argc > 1 && strcmp(argv[1], "--layered") == 0;

   /* drm-shim answers this open; no device of the host is touched. */
   int fd = open("/dev/dri/renderD128", O_RDWR | O_CLOEXEC);
   if (fd < 0) {
      perror("open (is the asahi drm-shim preloaded?)");
      return 1;
   }

   struct agx_device dev;
   memset(&dev, 0, sizeof(dev));
   dev.fd = fd;
   if (!agx_open_device(NULL, &dev)) {
      fprintf(stderr, "agx_open_device failed\n");
      return 1;
   }

   struct agx_bg_eot_cache cache;
   memset(&cache, 0, sizeof(cache));
   agx_bg_eot_init(&cache, &dev);

   static const unsigned sample_counts[] = {1, 2, 4};
   static const enum agx_bg_eot_op ops[] = {AGX_BG_CLEAR, AGX_BG_LOAD,
                                            AGX_EOT_STORE};

   for (unsigned f = 1; f < PIPE_FORMAT_COUNT; ++f) {
      if (!is_render_target_format(f))
         continue;
      for (unsigned s = 0; s < 3; ++s)
         for (unsigned o = 0; o < 3; ++o)
            emit(&cache, f, ops[o], sample_counts[s], layered);
   }

   agx_bg_eot_cleanup(&cache);
   agx_close_device(&dev);
   fprintf(stderr, "programs: %u\n", count);
   return 0;
}
