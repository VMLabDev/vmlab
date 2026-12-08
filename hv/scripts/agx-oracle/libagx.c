/*
 * The kernels of Mesa for asahi GZ17b (hv/docs/plans/phase-asahi/
 * GS1-GPU.md, GF26 and GD16): every precompiled variant of libagx for the
 * M1 (G13G), as Mesa's build leaves them in libagx_shaders.c, one corpus
 * line each. The harness of the translator (tests/libagx.rs) runs each
 * against a reference of ours on the host CPU.
 *
 * This file is ours. It links against the static libraries of a Mesa build
 * at the pin of GW2 (mesa-26.3.1), reads the table libagx_g13g[] that the
 * build made, and calls Mesa's disassembler; it copies none of Mesa's code.
 * It runs under Mesa's asahi drm-shim, as the other programs of the oracle.
 *
 *    libagx
 *
 * prints one line for each program of the table: its index, the header of
 * agx_precompiled_kernel_info that precedes its code (the offsets, the
 * registers, the workgroup size, the bytes of local memory and the
 * constants mapped as uniforms), the code, and Mesa's disassembly of its
 * preamble and main part. The names, the variants and the argument
 * structures come from libagx_shaders.h, which agx-oracle/libagx.py joins
 * to these lines.
 */

#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#include "asahi/compiler/agx_compile.h"
#include "asahi/isa/disasm.h"
#include "libagx_shaders.h"

static void
json_string(FILE *fp, const char *s)
{
   fputc('"', fp);
   for (; *s; ++s) {
      char c = *s;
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
disasm(const char *label, const uint8_t *code, size_t len)
{
   char *text = NULL;
   size_t size = 0;
   FILE *fp = open_memstream(&text, &size);
   bool errors = agx2_disassemble((uint8_t *)code, len, fp);
   fclose(fp);
   printf("\"%s_errors\":%s,\"%s\":", label, errors ? "true" : "false", label);
   json_string(stdout, text ? text : "");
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

   for (unsigned p = 0; p < LIBAGX_NUM_PROGRAMS; ++p) {
      const uint32_t *blob = libagx_g13g[p];
      struct agx_precompiled_kernel_info info;
      memcpy(&info, blob, sizeof(info));
      const uint8_t *code = (const uint8_t *)blob + sizeof(info);
      unsigned size = info.binary_size;
      bool preamble = info.nr_preamble_gprs > 0;

      printf("{\"program\":%u,\"local\":[%u,%u,%u],", p,
             info.workgroup_size[0], info.workgroup_size[1],
             info.workgroup_size[2]);
      printf("\"push_count\":%u,\"nr_gprs\":%u,\"nr_preamble_gprs\":%u,"
             "\"has_preamble\":%s,\"preamble_offset\":%u,\"main_offset\":%u,"
             "\"main_size\":%u,\"binary_size\":%u,\"local_bytes\":%u,"
             "\"rodata_offset\":%u,\"rodata_base_uniform\":%u,"
             "\"rodata_size\":%u,\"uses_txf\":%s,",
             info.push_count, info.nr_gprs, info.nr_preamble_gprs,
             preamble ? "true" : "false", info.preamble_offset,
             info.main_offset, info.main_size, size, info.local_size,
             info.rodata.offset, info.rodata.base_uniform, info.rodata.size_16,
             info.uses_txf ? "true" : "false");
      printf("\"code\":\"");
      for (unsigned i = 0; i < size; ++i)
         printf("%02x", code[i]);
      printf("\",");
      /* The code of a part runs to the next part or the constants. */
      unsigned ends[] = {info.preamble_offset, info.main_offset,
                         info.rodata.size_16 ? info.rodata.offset : size, size};
      unsigned main_end = size, pre_end = size;
      for (unsigned i = 0; i < 4; ++i) {
         if (ends[i] > info.main_offset && ends[i] < main_end)
            main_end = ends[i];
         if (preamble && ends[i] > info.preamble_offset && ends[i] < pre_end)
            pre_end = ends[i];
      }
      if (preamble) {
         disasm("preamble_disasm", code + info.preamble_offset,
                pre_end - info.preamble_offset);
         printf(",");
      }
      disasm("main_disasm", code + info.main_offset,
             main_end - info.main_offset);
      printf("}\n");
   }
   fprintf(stderr, "libagx programs: %u\n", (unsigned)LIBAGX_NUM_PROGRAMS);
   return 0;
}
