/*
 * The kernel sampling corpus of asahi #1843 (R2 of GZ23-REPORT.md) through
 * the front of Mesa's Vulkan driver (hv/docs/plans/phase-asahi/GS1-GPU.md,
 * GD22): a compute pipeline for each kernel of agx-oracle/vkc/, and the
 * driver's own read-back kernel, which it compiles when a command buffer
 * records vkCmdCopyImageToBuffer, made on Mesa's Vulkan driver for the AGX
 * (honeykrisp) running on Mesa's asahi drm-shim. With
 * AGX_MESA_DEBUG=shaders the compiler prints the NIR and the disassembly
 * of each program it writes, which vk_split.py cuts into the corpus.
 *
 * This file is ours and calls only the Vulkan API. No GPU and no device
 * node of the host is opened: the drm-shim answers every call, and no
 * command buffer is submitted.
 *
 *    vk_kernel <name> <comp.spv> ... [copy]
 *
 * prints "=== <name>" on stderr before each pipeline is made, and flushes,
 * so the compiler's output that follows on the same stream belongs to it.
 * The word `copy` records the copies of COPIES, each after its own
 * "=== <name>".
 *
 * The one set layout is the one of vk_sample.c, for the compute stage:
 * binding 0 and 1 a combined image sampler each, binding 2 a sampled
 * image, binding 3 a sampler, binding 4 an array of 64 combined image
 * samplers, binding 5 a storage buffer, binding 6 an array of 64 sampled
 * images. Bindings 7 and 8 are a storage image each (#1890: the loads of a
 * storage image, sparse too, which Mesa's preamble copies into a state
 * slot), after the others, so the offsets of bindings 0 to 6 are as
 * before. Sparse residency is turned on where the device has it.
 */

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

/* The copies recorded: the colour image of a dEQP case (a 2D image of
 * optimal tiling that is rendered to and read back), read back whole, and
 * at a level and a layer with offsets. */
struct copy {
   const char *name;
   VkFormat format;
   uint32_t levels, layers;
   uint32_t level, layer;
   VkOffset3D offset;
   VkExtent3D extent;
   VkDeviceSize buffer_offset;
   uint32_t row_length, image_height;
};

static const struct copy COPIES[] = {
   {"copy_rgba8", VK_FORMAT_R8G8B8A8_UNORM, 1, 1, 0, 0, {0, 0, 0},
    {64, 64, 1}, 0, 0, 0},
   {"copy_rgba8_level", VK_FORMAT_R8G8B8A8_UNORM, 3, 2, 1, 1, {3, 5, 0},
    {16, 8, 1}, 256, 20, 0},
   {"copy_rgba32f", VK_FORMAT_R32G32B32A32_SFLOAT, 1, 1, 0, 0, {0, 0, 0},
    {64, 64, 1}, 0, 0, 0},
};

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

static uint32_t
memory_type(VkPhysicalDevice phys, uint32_t bits)
{
   VkPhysicalDeviceMemoryProperties mp;
   vkGetPhysicalDeviceMemoryProperties(phys, &mp);
   for (uint32_t i = 0; i < mp.memoryTypeCount; i++) {
      if (bits & (1u << i))
         return i;
   }
   fprintf(stderr, "no memory type\n");
   exit(1);
}

static void
record_copy(VkPhysicalDevice phys, VkDevice dev, VkCommandPool pool,
            const struct copy *c)
{
   VkImageCreateInfo ii = {
      .sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
      .imageType = VK_IMAGE_TYPE_2D,
      .format = c->format,
      .extent = {64, 64, 1},
      .mipLevels = c->levels,
      .arrayLayers = c->layers,
      .samples = VK_SAMPLE_COUNT_1_BIT,
      .tiling = VK_IMAGE_TILING_OPTIMAL,
      .usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT |
               VK_IMAGE_USAGE_TRANSFER_SRC_BIT |
               VK_IMAGE_USAGE_TRANSFER_DST_BIT,
      .initialLayout = VK_IMAGE_LAYOUT_UNDEFINED,
   };
   VkImage image;
   CHECK(vkCreateImage(dev, &ii, NULL, &image));
   VkMemoryRequirements req;
   vkGetImageMemoryRequirements(dev, image, &req);
   VkMemoryAllocateInfo ai = {
      .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
      .allocationSize = req.size,
      .memoryTypeIndex = memory_type(phys, req.memoryTypeBits),
   };
   VkDeviceMemory image_memory;
   CHECK(vkAllocateMemory(dev, &ai, NULL, &image_memory));
   CHECK(vkBindImageMemory(dev, image, image_memory, 0));

   VkBufferCreateInfo bi = {
      .sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,
      .size = 1 << 20,
      .usage = VK_BUFFER_USAGE_TRANSFER_DST_BIT,
   };
   VkBuffer buffer;
   CHECK(vkCreateBuffer(dev, &bi, NULL, &buffer));
   vkGetBufferMemoryRequirements(dev, buffer, &req);
   ai.allocationSize = req.size;
   ai.memoryTypeIndex = memory_type(phys, req.memoryTypeBits);
   VkDeviceMemory buffer_memory;
   CHECK(vkAllocateMemory(dev, &ai, NULL, &buffer_memory));
   CHECK(vkBindBufferMemory(dev, buffer, buffer_memory, 0));

   VkCommandBufferAllocateInfo cai = {
      .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
      .commandPool = pool,
      .level = VK_COMMAND_BUFFER_LEVEL_PRIMARY,
      .commandBufferCount = 1,
   };
   VkCommandBuffer cb;
   CHECK(vkAllocateCommandBuffers(dev, &cai, &cb));
   VkCommandBufferBeginInfo begin = {
      .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
      .flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT,
   };
   CHECK(vkBeginCommandBuffer(cb, &begin));
   VkImageMemoryBarrier barrier = {
      .sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
      .srcAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT,
      .dstAccessMask = VK_ACCESS_TRANSFER_READ_BIT,
      .oldLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
      .newLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
      .srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
      .dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
      .image = image,
      .subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, c->levels, 0,
                           c->layers},
   };
   vkCmdPipelineBarrier(cb, VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
                        VK_PIPELINE_STAGE_TRANSFER_BIT, 0, 0, NULL, 0, NULL,
                        1, &barrier);
   VkBufferImageCopy region = {
      .bufferOffset = c->buffer_offset,
      .bufferRowLength = c->row_length,
      .bufferImageHeight = c->image_height,
      .imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, c->level, c->layer, 1},
      .imageOffset = c->offset,
      .imageExtent = c->extent,
   };
   vkCmdCopyImageToBuffer(cb, image, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                          buffer, 1, &region);
   CHECK(vkEndCommandBuffer(cb));
   fflush(stderr);
   vkFreeCommandBuffers(dev, pool, 1, &cb);
   vkDestroyBuffer(dev, buffer, NULL);
   vkFreeMemory(dev, buffer_memory, NULL);
   vkDestroyImage(dev, image, NULL);
   vkFreeMemory(dev, image_memory, NULL);
}

int
main(int argc, char **argv)
{
   if (argc < 2) {
      fprintf(stderr, "usage: %s <name> <comp.spv> ... [copy]\n", argv[0]);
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
   /* As vk_sample.c: custom border colours on, so the driver emulates the
    * border through a sampler of its heap (F2 of GZ21). */
   VkPhysicalDeviceCustomBorderColorFeaturesEXT border = {
      .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_CUSTOM_BORDER_COLOR_FEATURES_EXT,
      .customBorderColors = VK_TRUE,
      .customBorderColorWithoutFormat = VK_TRUE,
   };
   VkPhysicalDeviceFeatures have;
   vkGetPhysicalDeviceFeatures(phys, &have);
   VkPhysicalDeviceFeatures2 f2 = {
      .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2,
      .pNext = &border,
      .features = {
         .sparseBinding = have.sparseBinding,
         .sparseResidencyImage2D = have.sparseResidencyImage2D,
         .shaderResourceResidency = have.shaderResourceResidency,
      },
   };
   fprintf(stderr, "sparse residency 2D %u, shader residency %u\n",
           have.sparseResidencyImage2D, have.shaderResourceResidency);
   VkPhysicalDeviceVulkan12Features f12 = {
      .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES,
      .pNext = &f2,
      .descriptorIndexing = VK_TRUE,
      .shaderSampledImageArrayNonUniformIndexing = VK_TRUE,
   };
   VkPhysicalDeviceVulkan13Features f13 = {
      .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES,
      .pNext = &f12,
      .dynamicRendering = VK_TRUE,
   };
   const char *extensions[] = {VK_EXT_CUSTOM_BORDER_COLOR_EXTENSION_NAME};
   VkDeviceCreateInfo dci = {
      .sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
      .pNext = &f13,
      .queueCreateInfoCount = 1,
      .pQueueCreateInfos = &q,
      .enabledExtensionCount = 1,
      .ppEnabledExtensionNames = extensions,
   };
   VkDevice dev;
   CHECK(vkCreateDevice(phys, &dci, NULL, &dev));

   VkShaderStageFlags cs = VK_SHADER_STAGE_COMPUTE_BIT;
   VkDescriptorSetLayoutBinding b[9] = {
      {0, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, cs, NULL},
      {1, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, cs, NULL},
      {2, VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE, 1, cs, NULL},
      {3, VK_DESCRIPTOR_TYPE_SAMPLER, 1, cs, NULL},
      {4, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 64, cs, NULL},
      {5, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1, cs, NULL},
      {6, VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE, 64, cs, NULL},
      {7, VK_DESCRIPTOR_TYPE_STORAGE_IMAGE, 1, cs, NULL},
      {8, VK_DESCRIPTOR_TYPE_STORAGE_IMAGE, 1, cs, NULL},
   };
   VkDescriptorSetLayoutCreateInfo sli = {
      .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
      .bindingCount = 9,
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

   VkCommandPoolCreateInfo cpi = {
      .sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
      .queueFamilyIndex = 0,
   };
   VkCommandPool pool;
   CHECK(vkCreateCommandPool(dev, &cpi, NULL, &pool));

   for (int i = 1; i < argc;) {
      if (strcmp(argv[i], "copy") == 0) {
         for (size_t k = 0; k < sizeof(COPIES) / sizeof(COPIES[0]); k++) {
            fprintf(stderr, "=== %s\n", COPIES[k].name);
            fflush(stderr);
            record_copy(phys, dev, pool, &COPIES[k]);
         }
         i += 1;
         continue;
      }
      if (i + 1 >= argc) {
         fprintf(stderr, "%s: no module\n", argv[i]);
         return 2;
      }
      fprintf(stderr, "=== %s\n", argv[i]);
      fflush(stderr);
      VkShaderModule m = module(dev, argv[i + 1]);
      VkComputePipelineCreateInfo info = {
         .sType = VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO,
         .stage = {VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, NULL,
                   0, VK_SHADER_STAGE_COMPUTE_BIT, m, "main", NULL},
         .layout = layout,
      };
      VkPipeline p;
      CHECK(vkCreateComputePipelines(dev, VK_NULL_HANDLE, 1, &info, NULL, &p));
      fflush(stderr);
      vkDestroyPipeline(dev, p, NULL);
      vkDestroyShaderModule(dev, m, NULL);
      i += 2;
   }
   vkDestroyCommandPool(dev, pool, NULL);
   vkDestroyPipelineLayout(dev, layout, NULL);
   vkDestroyDescriptorSetLayout(dev, set, NULL);
   vkDestroyDevice(dev, NULL);
   vkDestroyInstance(inst, NULL);
   return 0;
}
