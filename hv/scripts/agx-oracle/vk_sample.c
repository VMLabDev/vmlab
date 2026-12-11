/*
 * The sampling corpus of asahi GZ23 through the front of Mesa's Vulkan
 * driver (hv/docs/plans/phase-asahi/GS1-GPU.md, GD22): a graphics pipeline
 * for each fragment shader of agx-oracle/vk/, made on Mesa's Vulkan driver
 * for the AGX (honeykrisp) running on Mesa's asahi drm-shim. With
 * AGX_MESA_DEBUG=shaders the compiler prints the NIR and the disassembly of
 * each program it writes, which vk_split.py cuts into the corpus.
 *
 * This file is ours and calls only the Vulkan API. No GPU and no device
 * node of the host is opened: the drm-shim answers every call.
 *
 *    vk_sample <quad.vert.spv> <name> <frag.spv> ...
 *
 * prints "=== <name>" on stderr before each pipeline is made, and flushes,
 * so the compiler's output that follows on the same stream belongs to it.
 * A name that starts with "vs_" names a vertex shader instead (GZ28x): its
 * pipeline has that vertex stage alone, with the rasterizer discarding.
 *
 * The one set layout: binding 0 and 1 a combined image sampler each,
 * binding 2 a sampled image, binding 3 a sampler; for GZ24, binding 4 an
 * array of 64 combined image samplers, binding 5 a storage buffer and
 * binding 6 an array of 64 sampled images, with the non-uniform indexing
 * of sampled images on (VK_EXT_descriptor_indexing, core in 1.2).
 */

#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <vulkan/vulkan.h>

#define CHECK(x)                                                              \
   do {                                                                       \
      VkResult r_ = (x);                                                      \
      if (r_ != VK_SUCCESS) {                                                 \
         fprintf(stderr, "%s: %d\n", #x, r_);                                 \
         exit(1);                                                             \
      }                                                                       \
   } while (0)

static void *
slurp(const char *path, size_t *size)
{
   FILE *f = fopen(path, "rb");
   if (!f) {
      perror(path);
      exit(1);
   }
   fseek(f, 0, SEEK_END);
   *size = ftell(f);
   fseek(f, 0, SEEK_SET);
   void *buf = malloc(*size);
   if (fread(buf, 1, *size, f) != *size) {
      perror(path);
      exit(1);
   }
   fclose(f);
   return buf;
}

static VkShaderModule
module(VkDevice dev, const char *path)
{
   size_t size;
   void *code = slurp(path, &size);
   VkShaderModuleCreateInfo info = {
      .sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
      .codeSize = size,
      .pCode = code,
   };
   VkShaderModule m;
   CHECK(vkCreateShaderModule(dev, &info, NULL, &m));
   free(code);
   return m;
}

int
main(int argc, char **argv)
{
   if (argc < 4 || (argc - 2) % 2 != 0) {
      fprintf(stderr, "usage: %s <vert.spv> <name> <frag.spv> ...\n", argv[0]);
      return 2;
   }
   setvbuf(stdout, NULL, _IONBF, 0);

   VkApplicationInfo app = {
      .sType = VK_STRUCTURE_TYPE_APPLICATION_INFO,
      .apiVersion = VK_API_VERSION_1_3,
   };
   VkInstanceCreateInfo ici = {
      .sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
      .pApplicationInfo = &app,
   };
   VkInstance inst;
   CHECK(vkCreateInstance(&ici, NULL, &inst));
   uint32_t n = 1;
   VkPhysicalDevice phys;
   VkResult r = vkEnumeratePhysicalDevices(inst, &n, &phys);
   if ((r != VK_SUCCESS && r != VK_INCOMPLETE) || n == 0) {
      fprintf(stderr, "no physical device\n");
      return 1;
   }
   VkPhysicalDeviceProperties props;
   vkGetPhysicalDeviceProperties(phys, &props);
   fprintf(stderr, "device %s\n", props.deviceName);

   float prio = 1.0f;
   VkDeviceQueueCreateInfo q = {
      .sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,
      .queueFamilyIndex = 0,
      .queueCount = 1,
      .pQueuePriorities = &prio,
   };
   /* Custom border colours on, as an application that uses them turns them
    * on: the driver then emulates the border in every sample, through a
    * sampler of its heap (F2 of GZ21). */
   VkPhysicalDeviceCustomBorderColorFeaturesEXT border = {
      .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_CUSTOM_BORDER_COLOR_FEATURES_EXT,
      .customBorderColors = VK_TRUE,
      .customBorderColorWithoutFormat = VK_TRUE,
   };
   VkPhysicalDeviceVulkan12Features f12 = {
      .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES,
      .pNext = &border,
      .descriptorIndexing = VK_TRUE,
      .shaderSampledImageArrayNonUniformIndexing = VK_TRUE,
   };
   VkPhysicalDeviceVulkan13Features f13 = {
      .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES,
      .pNext = &f12,
      .dynamicRendering = VK_TRUE,
   };
   /* GZ27b: the residency codes of the sparse corpus (vk-sparse/), where
    * the driver states the feature; the other programs do not use it. */
   VkPhysicalDeviceFeatures have;
   vkGetPhysicalDeviceFeatures(phys, &have);
   VkPhysicalDeviceFeatures core = {
      .shaderResourceResidency = have.shaderResourceResidency,
   };
   fprintf(stderr, "shaderResourceResidency %u\n", have.shaderResourceResidency);
   const char *extensions[] = {VK_EXT_CUSTOM_BORDER_COLOR_EXTENSION_NAME};
   VkDeviceCreateInfo dci = {
      .sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
      .pNext = &f13,
      .queueCreateInfoCount = 1,
      .pQueueCreateInfos = &q,
      .enabledExtensionCount = 1,
      .ppEnabledExtensionNames = extensions,
      .pEnabledFeatures = &core,
   };
   VkDevice dev;
   CHECK(vkCreateDevice(phys, &dci, NULL, &dev));

   VkDescriptorSetLayoutBinding b[7] = {
      {0, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1,
       VK_SHADER_STAGE_FRAGMENT_BIT, NULL},
      {1, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1,
       VK_SHADER_STAGE_FRAGMENT_BIT, NULL},
      {2, VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE, 1, VK_SHADER_STAGE_FRAGMENT_BIT,
       NULL},
      {3, VK_DESCRIPTOR_TYPE_SAMPLER, 1, VK_SHADER_STAGE_FRAGMENT_BIT, NULL},
      {4, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 64,
       VK_SHADER_STAGE_FRAGMENT_BIT, NULL},
      {5, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1, VK_SHADER_STAGE_FRAGMENT_BIT,
       NULL},
      {6, VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE, 64, VK_SHADER_STAGE_FRAGMENT_BIT,
       NULL},
   };
   VkDescriptorSetLayoutCreateInfo sli = {
      .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
      .bindingCount = 7,
      .pBindings = b,
   };
   VkDescriptorSetLayout set;
   CHECK(vkCreateDescriptorSetLayout(dev, &sli, NULL, &set));
   VkPipelineLayoutCreateInfo pli = {
      .sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
      .setLayoutCount = 1,
      .pSetLayouts = &set,
   };
   VkPipelineLayout layout;
   CHECK(vkCreatePipelineLayout(dev, &pli, NULL, &layout));

   VkShaderModule vs = module(dev, argv[1]);
   for (int i = 2; i + 1 < argc; i += 2) {
      fprintf(stderr, "=== %s\n", argv[i]);
      fflush(stderr);
      bool vertex = strncmp(argv[i], "vs_", 3) == 0;
      VkShaderModule fs = module(dev, argv[i + 1]);
      VkPipelineShaderStageCreateInfo stages[2] = {
         {VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, NULL, 0,
          VK_SHADER_STAGE_VERTEX_BIT, vertex ? fs : vs, "main", NULL},
         {VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, NULL, 0,
          VK_SHADER_STAGE_FRAGMENT_BIT, fs, "main", NULL},
      };
      VkPipelineVertexInputStateCreateInfo vi = {
         .sType = VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO,
      };
      VkPipelineInputAssemblyStateCreateInfo ia = {
         .sType = VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO,
         .topology = VK_PRIMITIVE_TOPOLOGY_TRIANGLE_STRIP,
      };
      VkViewport vp = {0, 0, 64, 64, 0, 1};
      VkRect2D sc = {{0, 0}, {64, 64}};
      VkPipelineViewportStateCreateInfo vps = {
         .sType = VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO,
         .viewportCount = 1,
         .pViewports = &vp,
         .scissorCount = 1,
         .pScissors = &sc,
      };
      VkPipelineRasterizationStateCreateInfo rs = {
         .sType = VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO,
         .rasterizerDiscardEnable = vertex,
         .lineWidth = 1.0f,
      };
      VkPipelineMultisampleStateCreateInfo ms = {
         .sType = VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO,
         .rasterizationSamples = VK_SAMPLE_COUNT_1_BIT,
      };
      VkPipelineColorBlendAttachmentState att = {
         .colorWriteMask = 0xf,
      };
      VkPipelineColorBlendStateCreateInfo cb = {
         .sType = VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO,
         .attachmentCount = 1,
         .pAttachments = &att,
      };
      VkFormat format = VK_FORMAT_R8G8B8A8_UNORM;
      VkPipelineRenderingCreateInfo ri = {
         .sType = VK_STRUCTURE_TYPE_PIPELINE_RENDERING_CREATE_INFO,
         .colorAttachmentCount = 1,
         .pColorAttachmentFormats = &format,
      };
      VkGraphicsPipelineCreateInfo gpi = {
         .sType = VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO,
         .pNext = &ri,
         .stageCount = vertex ? 1 : 2,
         .pStages = stages,
         .pVertexInputState = &vi,
         .pInputAssemblyState = &ia,
         .pViewportState = &vps,
         .pRasterizationState = &rs,
         .pMultisampleState = &ms,
         .pColorBlendState = &cb,
         .layout = layout,
      };
      VkPipeline p;
      CHECK(vkCreateGraphicsPipelines(dev, VK_NULL_HANDLE, 1, &gpi, NULL, &p));
      fflush(stderr);
      vkDestroyPipeline(dev, p, NULL);
      vkDestroyShaderModule(dev, fs, NULL);
   }
   vkDestroyShaderModule(dev, vs, NULL);
   vkDestroyPipelineLayout(dev, layout, NULL);
   vkDestroyDescriptorSetLayout(dev, set, NULL);
   vkDestroyDevice(dev, NULL);
   vkDestroyInstance(inst, NULL);
   return 0;
}
