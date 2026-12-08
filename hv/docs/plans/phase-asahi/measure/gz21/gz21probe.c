// GZ21 of hv/docs/plans/phase-asahi/GS1-GPU.md (GU16): the host Vulkan facts
// that the Vulkan driver stage (GS3) depends on, measured. Not feature code:
// a probe whose output is the table of GZ21-REPORT.md.
//
//   gz21probe <device> <spv-dir>
//
// <device> is `drm:<render minor>` (VK_EXT_physical_device_drm) or
// `llvmpipe`. The shaders of <spv-dir> are built by probe.sh. Output is
// `key = value` lines:
//
//   GH12  the descriptor indexing features and limits, and a draw whose
//         every pixel takes a texture, a sampler and a storage image by an
//         index of its own from arrays of 65,536, 4,000 and 65,536
//         descriptors, partly bound, half of them written after the bind
//   GH13  precise occlusion queries inside dynamic rendering, counted
//         against known scissors and the whole target, with 1 and with 4
//         samples
//   GH14  eight colour attachments, the local read of all eight in one
//         draw, and the layer output of a vertex shader
//   GH15  the ASTC LDR formats
//   GH16  VK_EXT_sample_locations and its properties
//
// Exit 0 when the probe ran, whatever it found. Only the Vulkan loader and
// libc.
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <vulkan/vulkan.h>

static void die(const char *what, long code) {
    fflush(stdout);
    fprintf(stderr, "gz21probe: %s: %ld\n", what, code);
    exit(2);
}

#define CHECK(call)                                                             \
    do {                                                                        \
        VkResult res_ = (call);                                                 \
        if (res_ != VK_SUCCESS) die(#call, res_);                               \
    } while (0)

#define MIN(a, b) ((a) < (b) ? (a) : (b))
#define BUF_SIZE (1u << 20)

struct gpu {
    VkInstance inst;
    VkPhysicalDevice phys;
    VkDevice dev;
    VkQueue queue;
    uint32_t family;
    VkPhysicalDeviceMemoryProperties mem;
    VkPhysicalDeviceLimits limits;
    VkPhysicalDeviceVulkan12Properties p12;
    int indexing, precise, local_read, out_layer, samples4;
    VkCommandPool pool;
    VkCommandBuffer cmd;
    VkFence fence;
    VkBuffer buf;
    VkDeviceMemory buf_mem;
    uint8_t *map;
    const char *spv;
};

struct image {
    VkImage image;
    VkDeviceMemory mem;
    VkImageView view;
    uint32_t w, h, layers;
};

static int has_ext(VkExtensionProperties *e, uint32_t n, const char *name) {
    for (uint32_t i = 0; i < n; i++)
        if (strcmp(e[i].extensionName, name) == 0) return 1;
    return 0;
}

static int pick(struct gpu *g, const char *want) {
    VkApplicationInfo app = {.sType = VK_STRUCTURE_TYPE_APPLICATION_INFO,
                             .pApplicationName = "gz21probe",
                             .apiVersion = VK_API_VERSION_1_3};
    VkInstanceCreateInfo ici = {.sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
                                .pApplicationInfo = &app};
    CHECK(vkCreateInstance(&ici, NULL, &g->inst));
    uint32_t n = 0;
    vkEnumeratePhysicalDevices(g->inst, &n, NULL);
    VkPhysicalDevice *list = calloc(n ? n : 1, sizeof *list);
    vkEnumeratePhysicalDevices(g->inst, &n, list);
    int minor = -1;
    if (strncmp(want, "drm:", 4) == 0) minor = atoi(want + 4);
    for (uint32_t i = 0; i < n; i++) {
        uint32_t ne = 0;
        vkEnumerateDeviceExtensionProperties(list[i], NULL, &ne, NULL);
        VkExtensionProperties *e = calloc(ne ? ne : 1, sizeof *e);
        vkEnumerateDeviceExtensionProperties(list[i], NULL, &ne, e);
        VkPhysicalDeviceDrmPropertiesEXT drm = {
            .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRM_PROPERTIES_EXT};
        VkPhysicalDeviceDriverProperties drv = {
            .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRIVER_PROPERTIES};
        if (has_ext(e, ne, "VK_EXT_physical_device_drm")) drv.pNext = &drm;
        VkPhysicalDeviceProperties2 p2 = {.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2,
                                          .pNext = &drv};
        vkGetPhysicalDeviceProperties2(list[i], &p2);
        free(e);
        int ok = minor >= 0 ? (drm.hasRender && (int)drm.renderMinor == minor)
                            : (drv.driverID == VK_DRIVER_ID_MESA_LLVMPIPE &&
                               strcmp(want, "llvmpipe") == 0);
        printf("seen = %s (%s, render minor %d)\n", p2.properties.deviceName, drv.driverName,
               drm.hasRender ? (int)drm.renderMinor : -1);
        if (ok) {
            g->phys = list[i];
            free(list);
            return 0;
        }
    }
    free(list);
    return -1;
}

static uint32_t memory_type(struct gpu *g, uint32_t bits, VkMemoryPropertyFlags want) {
    for (uint32_t i = 0; i < g->mem.memoryTypeCount; i++)
        if ((bits & (1u << i)) && (g->mem.memoryTypes[i].propertyFlags & want) == want) return i;
    die("no memory type", want);
    return 0;
}

// The ASTC LDR formats: 14 block sizes, UNORM and SRGB.
static void astc(struct gpu *g) {
    int sampled = 0, any = 0;
    for (VkFormat f = VK_FORMAT_ASTC_4x4_UNORM_BLOCK; f <= VK_FORMAT_ASTC_12x12_SRGB_BLOCK; f++) {
        VkFormatProperties fp;
        vkGetPhysicalDeviceFormatProperties(g->phys, f, &fp);
        if (fp.optimalTilingFeatures) any++;
        if (fp.optimalTilingFeatures & VK_FORMAT_FEATURE_SAMPLED_IMAGE_BIT) sampled++;
    }
    printf("gh15 ASTC LDR formats with any feature = %d of 28\n", any);
    printf("gh15 ASTC LDR formats sampled = %d of 28\n", sampled);
}

// The facts of the device, and the device with what the tests need.
static void device(struct gpu *g) {
    VkPhysicalDevice p = g->phys;
    uint32_t ne = 0;
    vkEnumerateDeviceExtensionProperties(p, NULL, &ne, NULL);
    VkExtensionProperties *e = calloc(ne ? ne : 1, sizeof *e);
    vkEnumerateDeviceExtensionProperties(p, NULL, &ne, e);
    int ext_local = has_ext(e, ne, "VK_KHR_dynamic_rendering_local_read");
    int ext_sloc = has_ext(e, ne, "VK_EXT_sample_locations");
    int ext_astc_hdr = has_ext(e, ne, "VK_EXT_texture_compression_astc_hdr");
    int ext_astc_decode = has_ext(e, ne, "VK_EXT_astc_decode_mode");
    free(e);

    VkPhysicalDeviceSampleLocationsPropertiesEXT sl = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SAMPLE_LOCATIONS_PROPERTIES_EXT};
    VkPhysicalDeviceDriverProperties drv = {.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRIVER_PROPERTIES};
    g->p12 = (VkPhysicalDeviceVulkan12Properties){
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_PROPERTIES};
    VkPhysicalDeviceDescriptorIndexingProperties di = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DESCRIPTOR_INDEXING_PROPERTIES, .pNext = &drv};
    if (ext_sloc) drv.pNext = &sl;
    VkPhysicalDeviceProperties2 p2 = {.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2,
                                      .pNext = &di};
    vkGetPhysicalDeviceProperties2(p, &p2);
    VkPhysicalDeviceProperties *pr = &p2.properties;
    g->limits = pr->limits;
    printf("device = %s\n", pr->deviceName);
    printf("driver = %s\n", drv.driverName);
    printf("driver_info = %s\n", drv.driverInfo);
    printf("api = %u.%u.%u\n", VK_API_VERSION_MAJOR(pr->apiVersion),
           VK_API_VERSION_MINOR(pr->apiVersion), VK_API_VERSION_PATCH(pr->apiVersion));
    printf("conformance = %u.%u.%u.%u\n", drv.conformanceVersion.major,
           drv.conformanceVersion.minor, drv.conformanceVersion.subminor,
           drv.conformanceVersion.patch);

    VkPhysicalDeviceDynamicRenderingLocalReadFeaturesKHR lr = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DYNAMIC_RENDERING_LOCAL_READ_FEATURES_KHR};
    VkPhysicalDeviceVulkan13Features f13 = {.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES};
    VkPhysicalDeviceVulkan12Features f12 = {.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES,
                                            .pNext = &f13};
    if (ext_local) f13.pNext = &lr;
    VkPhysicalDeviceFeatures2 f2 = {.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2, .pNext = &f12};
    vkGetPhysicalDeviceFeatures2(p, &f2);

#define F12(name) printf("gh12 feature " #name " = %u\n", f12.name)
    F12(descriptorIndexing);
    F12(runtimeDescriptorArray);
    F12(shaderSampledImageArrayNonUniformIndexing);
    F12(shaderStorageImageArrayNonUniformIndexing);
    F12(shaderStorageBufferArrayNonUniformIndexing);
    F12(shaderInputAttachmentArrayNonUniformIndexing);
    F12(descriptorBindingSampledImageUpdateAfterBind);
    F12(descriptorBindingStorageImageUpdateAfterBind);
    F12(descriptorBindingUpdateUnusedWhilePending);
    F12(descriptorBindingPartiallyBound);
    F12(descriptorBindingVariableDescriptorCount);
#undef F12
#define DI(name) printf("gh12 limit " #name " = %u\n", di.name)
    DI(maxUpdateAfterBindDescriptorsInAllPools);
    DI(maxPerStageDescriptorUpdateAfterBindSamplers);
    DI(maxPerStageDescriptorUpdateAfterBindSampledImages);
    DI(maxPerStageDescriptorUpdateAfterBindStorageImages);
    DI(maxPerStageUpdateAfterBindResources);
    DI(maxDescriptorSetUpdateAfterBindSamplers);
    DI(maxDescriptorSetUpdateAfterBindSampledImages);
    DI(maxDescriptorSetUpdateAfterBindStorageImages);
    DI(shaderSampledImageArrayNonUniformIndexingNative);
    DI(shaderStorageImageArrayNonUniformIndexingNative);
#undef DI
    printf("gh12 limit maxSamplerAllocationCount = %u\n", pr->limits.maxSamplerAllocationCount);
    printf("gh12 limit maxPerStageDescriptorSamplers = %u\n", pr->limits.maxPerStageDescriptorSamplers);
    printf("gh12 limit maxPerStageDescriptorSampledImages = %u\n",
           pr->limits.maxPerStageDescriptorSampledImages);
    printf("gh12 limit maxPerStageDescriptorStorageImages = %u\n",
           pr->limits.maxPerStageDescriptorStorageImages);
    printf("gh13 feature occlusionQueryPrecise = %u\n", f2.features.occlusionQueryPrecise);
    printf("gh13 feature inheritedQueries = %u\n", f2.features.inheritedQueries);
    printf("gh13 feature dynamicRendering = %u\n", f13.dynamicRendering);
    printf("gh14 limit maxColorAttachments = %u\n", pr->limits.maxColorAttachments);
    printf("gh14 limit maxFramebufferLayers = %u\n", pr->limits.maxFramebufferLayers);
    printf("gh14 limit maxPerStageDescriptorInputAttachments = %u\n",
           pr->limits.maxPerStageDescriptorInputAttachments);
    printf("gh14 limit framebufferColorSampleCounts = 0x%x\n", pr->limits.framebufferColorSampleCounts);
    printf("gh14 feature independentBlend = %u\n", f2.features.independentBlend);
    printf("gh14 feature shaderOutputLayer = %u\n", f12.shaderOutputLayer);
    printf("gh14 feature shaderOutputViewportIndex = %u\n", f12.shaderOutputViewportIndex);
    printf("gh14 ext VK_KHR_dynamic_rendering_local_read = %s\n", ext_local ? "yes" : "no");
    printf("gh14 feature dynamicRenderingLocalRead = %u\n", lr.dynamicRenderingLocalRead);
    printf("gh15 feature textureCompressionASTC_LDR = %u\n", f2.features.textureCompressionASTC_LDR);
    printf("gh15 feature textureCompressionETC2 = %u\n", f2.features.textureCompressionETC2);
    printf("gh15 feature textureCompressionBC = %u\n", f2.features.textureCompressionBC);
    printf("gh15 ext VK_EXT_texture_compression_astc_hdr = %s\n", ext_astc_hdr ? "yes" : "no");
    printf("gh15 ext VK_EXT_astc_decode_mode = %s\n", ext_astc_decode ? "yes" : "no");
    astc(g);
    printf("gh16 ext VK_EXT_sample_locations = %s\n", ext_sloc ? "yes" : "no");
    if (ext_sloc) {
        printf("gh16 sampleLocationSampleCounts = 0x%x\n", sl.sampleLocationSampleCounts);
        printf("gh16 maxSampleLocationGridSize = %u %u\n", sl.maxSampleLocationGridSize.width,
               sl.maxSampleLocationGridSize.height);
        printf("gh16 sampleLocationCoordinateRange = %g %g\n", sl.sampleLocationCoordinateRange[0],
               sl.sampleLocationCoordinateRange[1]);
        printf("gh16 sampleLocationSubPixelBits = %u\n", sl.sampleLocationSubPixelBits);
        printf("gh16 variableSampleLocations = %u\n", sl.variableSampleLocations);
    }
    printf("gh16 limit standardSampleLocations = %u\n", pr->limits.standardSampleLocations);

    g->p12.maxPerStageDescriptorUpdateAfterBindSamplers = di.maxPerStageDescriptorUpdateAfterBindSamplers;
    g->p12.maxPerStageDescriptorUpdateAfterBindSampledImages =
        di.maxPerStageDescriptorUpdateAfterBindSampledImages;
    g->p12.maxPerStageDescriptorUpdateAfterBindStorageImages =
        di.maxPerStageDescriptorUpdateAfterBindStorageImages;
    g->p12.maxPerStageUpdateAfterBindResources = di.maxPerStageUpdateAfterBindResources;
    g->p12.maxDescriptorSetUpdateAfterBindSamplers = di.maxDescriptorSetUpdateAfterBindSamplers;
    g->p12.maxDescriptorSetUpdateAfterBindSampledImages = di.maxDescriptorSetUpdateAfterBindSampledImages;
    g->p12.maxDescriptorSetUpdateAfterBindStorageImages = di.maxDescriptorSetUpdateAfterBindStorageImages;
    g->p12.maxUpdateAfterBindDescriptorsInAllPools = di.maxUpdateAfterBindDescriptorsInAllPools;
    g->indexing = f12.runtimeDescriptorArray && f12.shaderSampledImageArrayNonUniformIndexing &&
                  f12.shaderStorageImageArrayNonUniformIndexing &&
                  f12.descriptorBindingSampledImageUpdateAfterBind &&
                  f12.descriptorBindingStorageImageUpdateAfterBind &&
                  f12.descriptorBindingPartiallyBound && f12.descriptorBindingVariableDescriptorCount;
    g->precise = f2.features.occlusionQueryPrecise;
    g->local_read = lr.dynamicRenderingLocalRead;
    g->out_layer = f12.shaderOutputLayer;
    g->samples4 = (pr->limits.framebufferColorSampleCounts & VK_SAMPLE_COUNT_4_BIT) != 0;
    vkGetPhysicalDeviceMemoryProperties(p, &g->mem);
    if (!f13.dynamicRendering) die("no dynamicRendering", 0);

    uint32_t nq = 0;
    vkGetPhysicalDeviceQueueFamilyProperties(p, &nq, NULL);
    VkQueueFamilyProperties *q = calloc(nq, sizeof *q);
    vkGetPhysicalDeviceQueueFamilyProperties(p, &nq, q);
    g->family = UINT32_MAX;
    for (uint32_t i = 0; i < nq && g->family == UINT32_MAX; i++)
        if (q[i].queueFlags & VK_QUEUE_GRAPHICS_BIT) g->family = i;
    free(q);
    if (g->family == UINT32_MAX) die("no graphics queue", 0);

    // Only the features that the tests name.
    VkPhysicalDeviceDynamicRenderingLocalReadFeaturesKHR elr = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DYNAMIC_RENDERING_LOCAL_READ_FEATURES_KHR,
        .dynamicRenderingLocalRead = lr.dynamicRenderingLocalRead};
    VkPhysicalDeviceVulkan13Features e13 = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES,
        .pNext = g->local_read ? &elr : NULL,
        .dynamicRendering = VK_TRUE};
    VkPhysicalDeviceVulkan12Features e12 = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES,
        .pNext = &e13,
        .descriptorIndexing = f12.descriptorIndexing,
        .runtimeDescriptorArray = f12.runtimeDescriptorArray,
        .shaderSampledImageArrayNonUniformIndexing = f12.shaderSampledImageArrayNonUniformIndexing,
        .shaderStorageImageArrayNonUniformIndexing = f12.shaderStorageImageArrayNonUniformIndexing,
        .descriptorBindingSampledImageUpdateAfterBind = f12.descriptorBindingSampledImageUpdateAfterBind,
        .descriptorBindingStorageImageUpdateAfterBind = f12.descriptorBindingStorageImageUpdateAfterBind,
        .descriptorBindingPartiallyBound = f12.descriptorBindingPartiallyBound,
        .descriptorBindingVariableDescriptorCount = f12.descriptorBindingVariableDescriptorCount,
        .shaderOutputLayer = f12.shaderOutputLayer};
    VkPhysicalDeviceFeatures2 e2 = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2,
        .pNext = &e12,
        .features = {.occlusionQueryPrecise = f2.features.occlusionQueryPrecise,
                     .independentBlend = f2.features.independentBlend}};
    const char *exts[1];
    uint32_t next = 0;
    if (g->local_read) exts[next++] = "VK_KHR_dynamic_rendering_local_read";
    float prio = 1.0f;
    VkDeviceQueueCreateInfo qci = {.sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,
                                   .queueFamilyIndex = g->family, .queueCount = 1,
                                   .pQueuePriorities = &prio};
    VkDeviceCreateInfo dci = {.sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO, .pNext = &e2,
                              .queueCreateInfoCount = 1, .pQueueCreateInfos = &qci,
                              .enabledExtensionCount = next, .ppEnabledExtensionNames = exts};
    CHECK(vkCreateDevice(p, &dci, NULL, &g->dev));
    vkGetDeviceQueue(g->dev, g->family, 0, &g->queue);

    VkCommandPoolCreateInfo pci = {.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
                                   .flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT,
                                   .queueFamilyIndex = g->family};
    CHECK(vkCreateCommandPool(g->dev, &pci, NULL, &g->pool));
    VkCommandBufferAllocateInfo cai = {.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
                                       .commandPool = g->pool,
                                       .level = VK_COMMAND_BUFFER_LEVEL_PRIMARY,
                                       .commandBufferCount = 1};
    CHECK(vkAllocateCommandBuffers(g->dev, &cai, &g->cmd));
    VkFenceCreateInfo fci = {.sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};
    CHECK(vkCreateFence(g->dev, &fci, NULL, &g->fence));

    // One mapped buffer for the indices and for every read-back.
    VkBufferCreateInfo bci = {.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO, .size = BUF_SIZE,
                              .usage = VK_BUFFER_USAGE_STORAGE_BUFFER_BIT |
                                       VK_BUFFER_USAGE_TRANSFER_SRC_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT};
    CHECK(vkCreateBuffer(g->dev, &bci, NULL, &g->buf));
    VkMemoryRequirements req;
    vkGetBufferMemoryRequirements(g->dev, g->buf, &req);
    VkMemoryAllocateInfo mai = {
        .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, .allocationSize = req.size,
        .memoryTypeIndex = memory_type(g, req.memoryTypeBits,
                                       VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT |
                                           VK_MEMORY_PROPERTY_HOST_COHERENT_BIT)};
    CHECK(vkAllocateMemory(g->dev, &mai, NULL, &g->buf_mem));
    CHECK(vkBindBufferMemory(g->dev, g->buf, g->buf_mem, 0));
    void *map;
    CHECK(vkMapMemory(g->dev, g->buf_mem, 0, VK_WHOLE_SIZE, 0, &map));
    g->map = map;
}

static VkShaderModule module(struct gpu *g, const char *name) {
    char path[512];
    snprintf(path, sizeof path, "%s/%s", g->spv, name);
    FILE *f = fopen(path, "rb");
    if (!f) die(path, 0);
    fseek(f, 0, SEEK_END);
    long size = ftell(f);
    fseek(f, 0, SEEK_SET);
    uint32_t *code = malloc(size);
    if (fread(code, 1, size, f) != (size_t)size) die("short read", size);
    fclose(f);
    VkShaderModuleCreateInfo smci = {.sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
                                     .codeSize = size, .pCode = code};
    VkShaderModule m;
    CHECK(vkCreateShaderModule(g->dev, &smci, NULL, &m));
    free(code);
    return m;
}

static struct image image(struct gpu *g, VkFormat format, uint32_t w, uint32_t h, uint32_t layers,
                          VkSampleCountFlagBits samples, VkImageUsageFlags usage) {
    struct image im = {.w = w, .h = h, .layers = layers};
    VkImageCreateInfo ici = {.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
                             .imageType = VK_IMAGE_TYPE_2D, .format = format,
                             .extent = {w, h, 1}, .mipLevels = 1, .arrayLayers = layers,
                             .samples = samples, .tiling = VK_IMAGE_TILING_OPTIMAL, .usage = usage,
                             .initialLayout = VK_IMAGE_LAYOUT_UNDEFINED};
    CHECK(vkCreateImage(g->dev, &ici, NULL, &im.image));
    VkMemoryRequirements req;
    vkGetImageMemoryRequirements(g->dev, im.image, &req);
    VkMemoryAllocateInfo mai = {.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
                                .allocationSize = req.size,
                                .memoryTypeIndex = memory_type(g, req.memoryTypeBits, 0)};
    CHECK(vkAllocateMemory(g->dev, &mai, NULL, &im.mem));
    CHECK(vkBindImageMemory(g->dev, im.image, im.mem, 0));
    VkImageViewCreateInfo vci = {
        .sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO, .image = im.image,
        .viewType = layers > 1 ? VK_IMAGE_VIEW_TYPE_2D_ARRAY : VK_IMAGE_VIEW_TYPE_2D,
        .format = format,
        .subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, layers}};
    CHECK(vkCreateImageView(g->dev, &vci, NULL, &im.view));
    return im;
}

static void drop(struct gpu *g, struct image *im) {
    vkDestroyImageView(g->dev, im->view, NULL);
    vkDestroyImage(g->dev, im->image, NULL);
    vkFreeMemory(g->dev, im->mem, NULL);
}

static void begin(struct gpu *g) {
    VkCommandBufferBeginInfo bi = {.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
                                   .flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT};
    CHECK(vkBeginCommandBuffer(g->cmd, &bi));
}

static void submit(struct gpu *g) {
    CHECK(vkEndCommandBuffer(g->cmd));
    VkSubmitInfo si = {.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO, .commandBufferCount = 1,
                       .pCommandBuffers = &g->cmd};
    CHECK(vkQueueSubmit(g->queue, 1, &si, g->fence));
    CHECK(vkWaitForFences(g->dev, 1, &g->fence, VK_TRUE, UINT64_MAX));
    CHECK(vkResetFences(g->dev, 1, &g->fence));
}

// A layout change with every stage and access on both sides: the probe has
// no use for a narrow one.
static void move(struct gpu *g, struct image *im, VkImageLayout from, VkImageLayout to) {
    VkImageMemoryBarrier b = {
        .sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
        .srcAccessMask = VK_ACCESS_MEMORY_READ_BIT | VK_ACCESS_MEMORY_WRITE_BIT,
        .dstAccessMask = VK_ACCESS_MEMORY_READ_BIT | VK_ACCESS_MEMORY_WRITE_BIT,
        .oldLayout = from, .newLayout = to,
        .srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
        .dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED, .image = im->image,
        .subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, im->layers}};
    vkCmdPipelineBarrier(g->cmd, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT,
                         VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, 0, 0, NULL, 0, NULL, 1, &b);
}

// Copies every layer of an image in TRANSFER_SRC layout to the buffer.
static void read_back(struct gpu *g, struct image *im, VkDeviceSize offset) {
    VkBufferImageCopy c = {.bufferOffset = offset,
                           .imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, im->layers},
                           .imageExtent = {im->w, im->h, 1}};
    vkCmdCopyImageToBuffer(g->cmd, im->image, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, g->buf, 1, &c);
}

struct pipe {
    const char *vs, *fs;
    VkPipelineLayout layout;
    uint32_t colours;
    VkFormat format[8];
    VkSampleCountFlagBits samples;
};

static VkPipeline pipeline(struct gpu *g, const struct pipe *c) {
    VkShaderModule vs = module(g, c->vs), fs = module(g, c->fs);
    VkPipelineShaderStageCreateInfo stages[2] = {
        {.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
         .stage = VK_SHADER_STAGE_VERTEX_BIT, .module = vs, .pName = "main"},
        {.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
         .stage = VK_SHADER_STAGE_FRAGMENT_BIT, .module = fs, .pName = "main"}};
    VkPipelineVertexInputStateCreateInfo vi = {
        .sType = VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO};
    VkPipelineInputAssemblyStateCreateInfo ia = {
        .sType = VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO,
        .topology = VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST};
    VkPipelineViewportStateCreateInfo vp = {.sType = VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO,
                                            .viewportCount = 1, .scissorCount = 1};
    VkPipelineRasterizationStateCreateInfo rs = {
        .sType = VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO,
        .polygonMode = VK_POLYGON_MODE_FILL, .cullMode = VK_CULL_MODE_NONE, .lineWidth = 1.0f};
    VkPipelineMultisampleStateCreateInfo ms = {
        .sType = VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO,
        .rasterizationSamples = c->samples};
    VkPipelineColorBlendAttachmentState att[8];
    for (uint32_t i = 0; i < 8; i++)
        att[i] = (VkPipelineColorBlendAttachmentState){.colorWriteMask = 0xf};
    VkPipelineColorBlendStateCreateInfo cb = {
        .sType = VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO,
        .attachmentCount = c->colours, .pAttachments = att};
    VkDynamicState dyn[2] = {VK_DYNAMIC_STATE_VIEWPORT, VK_DYNAMIC_STATE_SCISSOR};
    VkPipelineDynamicStateCreateInfo ds = {.sType = VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO,
                                           .dynamicStateCount = 2, .pDynamicStates = dyn};
    VkPipelineRenderingCreateInfo ri = {.sType = VK_STRUCTURE_TYPE_PIPELINE_RENDERING_CREATE_INFO,
                                        .colorAttachmentCount = c->colours,
                                        .pColorAttachmentFormats = c->format};
    VkGraphicsPipelineCreateInfo gci = {
        .sType = VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO, .pNext = &ri,
        .stageCount = 2, .pStages = stages, .pVertexInputState = &vi, .pInputAssemblyState = &ia,
        .pViewportState = &vp, .pRasterizationState = &rs, .pMultisampleState = &ms,
        .pColorBlendState = &cb, .pDynamicState = &ds, .layout = c->layout};
    VkPipeline pipe;
    CHECK(vkCreateGraphicsPipelines(g->dev, VK_NULL_HANDLE, 1, &gci, NULL, &pipe));
    vkDestroyShaderModule(g->dev, vs, NULL);
    vkDestroyShaderModule(g->dev, fs, NULL);
    return pipe;
}

static void area(struct gpu *g, int32_t x, int32_t y, uint32_t w, uint32_t h) {
    VkRect2D sc = {{x, y}, {w, h}};
    vkCmdSetScissor(g->cmd, 0, 1, &sc);
}

static void rendering(struct gpu *g, struct image *im, uint32_t n, VkImageLayout layout) {
    VkRenderingAttachmentInfo att[8];
    for (uint32_t i = 0; i < n; i++)
        att[i] = (VkRenderingAttachmentInfo){.sType = VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO,
                                             .imageView = im[i].view, .imageLayout = layout,
                                             .loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR,
                                             .storeOp = VK_ATTACHMENT_STORE_OP_STORE};
    VkRenderingInfo ri = {.sType = VK_STRUCTURE_TYPE_RENDERING_INFO,
                          .renderArea = {{0, 0}, {im[0].w, im[0].h}}, .layerCount = im[0].layers,
                          .colorAttachmentCount = n, .pColorAttachments = att};
    vkCmdBeginRendering(g->cmd, &ri);
    VkViewport vp = {0, 0, (float)im[0].w, (float)im[0].h, 0, 1};
    vkCmdSetViewport(g->cmd, 0, 1, &vp);
    area(g, 0, 0, im[0].w, im[0].h);
}

static VkPipelineLayout layout_of(struct gpu *g, VkDescriptorSetLayout *dsl) {
    VkPipelineLayoutCreateInfo lci = {.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
                                      .setLayoutCount = dsl ? 1 : 0, .pSetLayouts = dsl};
    VkPipelineLayout l;
    CHECK(vkCreatePipelineLayout(g->dev, &lci, NULL, &l));
    return l;
}

// GH12.
static void indexing(struct gpu *g) {
    if (!g->indexing) {
        printf("gh12 draw = skipped, a feature is missing\n");
        return;
    }
    uint32_t ns = MIN(4000u, MIN(g->p12.maxDescriptorSetUpdateAfterBindSamplers,
                                 MIN(g->p12.maxPerStageDescriptorUpdateAfterBindSamplers,
                                     g->limits.maxSamplerAllocationCount)));
    uint32_t nt = MIN(65536u, MIN(g->p12.maxDescriptorSetUpdateAfterBindSampledImages,
                                  g->p12.maxPerStageDescriptorUpdateAfterBindSampledImages));
    uint32_t ni = MIN(65536u, MIN(g->p12.maxDescriptorSetUpdateAfterBindStorageImages,
                                  g->p12.maxPerStageDescriptorUpdateAfterBindStorageImages));
    uint64_t room = MIN(g->p12.maxPerStageUpdateAfterBindResources,
                        g->p12.maxUpdateAfterBindDescriptorsInAllPools);
    while ((uint64_t)ns + nt + ni + 1 > room && (nt > 16 || ni > 4)) {
        if (nt > 16) nt /= 2;
        if (ni > 4) ni /= 2;
    }
    printf("gh12 array sizes = %u samplers, %u sampled images, %u storage images\n", ns, nt, ni);

    VkDescriptorSetLayoutBinding b[4] = {
        {.binding = 0, .descriptorType = VK_DESCRIPTOR_TYPE_SAMPLER, .descriptorCount = ns,
         .stageFlags = VK_SHADER_STAGE_FRAGMENT_BIT},
        {.binding = 1, .descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, .descriptorCount = 1,
         .stageFlags = VK_SHADER_STAGE_FRAGMENT_BIT},
        {.binding = 2, .descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE, .descriptorCount = ni,
         .stageFlags = VK_SHADER_STAGE_FRAGMENT_BIT},
        {.binding = 3, .descriptorType = VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE, .descriptorCount = nt,
         .stageFlags = VK_SHADER_STAGE_FRAGMENT_BIT}};
    VkDescriptorBindingFlags arr = VK_DESCRIPTOR_BINDING_UPDATE_AFTER_BIND_BIT |
                                   VK_DESCRIPTOR_BINDING_PARTIALLY_BOUND_BIT;
    VkDescriptorBindingFlags flags[4] = {arr, 0, arr,
                                         arr | VK_DESCRIPTOR_BINDING_VARIABLE_DESCRIPTOR_COUNT_BIT};
    VkDescriptorSetLayoutBindingFlagsCreateInfo bf = {
        .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_BINDING_FLAGS_CREATE_INFO,
        .bindingCount = 4, .pBindingFlags = flags};
    VkDescriptorSetLayoutCreateInfo dslci = {
        .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO, .pNext = &bf,
        .flags = VK_DESCRIPTOR_SET_LAYOUT_CREATE_UPDATE_AFTER_BIND_POOL_BIT,
        .bindingCount = 4, .pBindings = b};
    VkDescriptorSetLayout dsl;
    CHECK(vkCreateDescriptorSetLayout(g->dev, &dslci, NULL, &dsl));
    VkDescriptorPoolSize ps[4] = {{VK_DESCRIPTOR_TYPE_SAMPLER, ns},
                                  {VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1},
                                  {VK_DESCRIPTOR_TYPE_STORAGE_IMAGE, ni},
                                  {VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE, nt}};
    VkDescriptorPoolCreateInfo dpci = {.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO,
                                       .flags = VK_DESCRIPTOR_POOL_CREATE_UPDATE_AFTER_BIND_BIT,
                                       .maxSets = 1, .poolSizeCount = 4, .pPoolSizes = ps};
    VkDescriptorPool dpool;
    CHECK(vkCreateDescriptorPool(g->dev, &dpci, NULL, &dpool));
    VkDescriptorSetVariableDescriptorCountAllocateInfo vc = {
        .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_VARIABLE_DESCRIPTOR_COUNT_ALLOCATE_INFO,
        .descriptorSetCount = 1, .pDescriptorCounts = &nt};
    VkDescriptorSetAllocateInfo dsai = {.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
                                        .pNext = &vc, .descriptorPool = dpool,
                                        .descriptorSetCount = 1, .pSetLayouts = &dsl};
    VkDescriptorSet set;
    CHECK(vkAllocateDescriptorSets(g->dev, &dsai, &set));

    // The samplers, all bound: an odd one has a white border.
    VkSampler *smp = calloc(ns, sizeof *smp);
    VkDescriptorImageInfo *sinfo = calloc(ns, sizeof *sinfo);
    for (uint32_t i = 0; i < ns; i++) {
        VkSamplerAddressMode mode = (i & 1) ? VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_BORDER
                                            : VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE;
        VkSamplerCreateInfo sci = {.sType = VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO,
                                   .magFilter = VK_FILTER_NEAREST, .minFilter = VK_FILTER_NEAREST,
                                   .addressModeU = mode, .addressModeV = mode, .addressModeW = mode,
                                   .maxLod = (float)(i >> 1) / 512.0f,
                                   .borderColor = VK_BORDER_COLOR_FLOAT_OPAQUE_WHITE};
        CHECK(vkCreateSampler(g->dev, &sci, NULL, &smp[i]));
        sinfo[i].sampler = smp[i];
    }
    VkWriteDescriptorSet ws = {.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, .dstSet = set,
                               .dstBinding = 0, .descriptorCount = ns,
                               .descriptorType = VK_DESCRIPTOR_TYPE_SAMPLER, .pImageInfo = sinfo};
    vkUpdateDescriptorSets(g->dev, 1, &ws, 0, NULL);
    VkDescriptorBufferInfo binfo = {g->buf, 0, 4096};
    VkWriteDescriptorSet wb = {.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, .dstSet = set,
                               .dstBinding = 1, .descriptorCount = 1,
                               .descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
                               .pBufferInfo = &binfo};
    vkUpdateDescriptorSets(g->dev, 1, &wb, 0, NULL);

    // 16 textures and 4 storage images of one texel, spread over the arrays.
    struct image tex[16], img[4], target[2];
    uint32_t tslot[16], islot[4];
    begin(g);
    for (uint32_t t = 0; t < 16; t++) {
        tslot[t] = (uint32_t)((uint64_t)t * (nt - 1) / 15);
        tex[t] = image(g, VK_FORMAT_R8G8B8A8_UNORM, 1, 1, 1, VK_SAMPLE_COUNT_1_BIT,
                       VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT);
        move(g, &tex[t], VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL);
        VkClearColorValue c = {.float32 = {10.0f * (t + 1) / 255.0f, t / 255.0f,
                                           (255.0f - t) / 255.0f, 1.0f}};
        VkImageSubresourceRange r = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
        vkCmdClearColorImage(g->cmd, tex[t].image, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, &c, 1, &r);
        move(g, &tex[t], VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL);
    }
    for (uint32_t k = 0; k < 4; k++) {
        islot[k] = (uint32_t)((uint64_t)k * (ni - 1) / 3);
        img[k] = image(g, VK_FORMAT_R32_UINT, 1, 1, 1, VK_SAMPLE_COUNT_1_BIT,
                       VK_IMAGE_USAGE_STORAGE_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT);
        move(g, &img[k], VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_GENERAL);
        VkClearColorValue c = {.uint32 = {0xa0000000u + k}};
        VkImageSubresourceRange r = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
        vkCmdClearColorImage(g->cmd, img[k].image, VK_IMAGE_LAYOUT_GENERAL, &c, 1, &r);
    }
    submit(g);
    printf("gh12 texture slots = %u .. %u, storage image slots = %u .. %u\n", tslot[0], tslot[15],
           islot[0], islot[3]);

    uint32_t *idx = (uint32_t *)g->map;
    for (uint32_t p = 0; p < 256; p++) {
        idx[4 * p + 0] = tslot[p % 16];
        idx[4 * p + 1] = (p * 997u) % ns;
        idx[4 * p + 2] = islot[(p / 16) % 4];
        idx[4 * p + 3] = 0;
    }

    target[0] = image(g, VK_FORMAT_R8G8B8A8_UNORM, 16, 16, 1, VK_SAMPLE_COUNT_1_BIT,
                      VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT);
    target[1] = image(g, VK_FORMAT_R32_UINT, 16, 16, 1, VK_SAMPLE_COUNT_1_BIT,
                      VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT);
    VkPipelineLayout layout = layout_of(g, &dsl);
    struct pipe cfg = {.vs = "full.vert.spv", .fs = "index.frag.spv", .layout = layout, .colours = 2,
                       .format = {VK_FORMAT_R8G8B8A8_UNORM, VK_FORMAT_R32_UINT},
                       .samples = VK_SAMPLE_COUNT_1_BIT};
    VkPipeline pipe = pipeline(g, &cfg);

    // Half of the image descriptors before the bind, half after it.
#define WRITE_TEX(t)                                                                            \
    do {                                                                                        \
        VkDescriptorImageInfo ii = {.imageView = tex[t].view,                                   \
                                    .imageLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL};   \
        VkWriteDescriptorSet w = {.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, .dstSet = set, \
                                  .dstBinding = 3, .dstArrayElement = tslot[t],                 \
                                  .descriptorCount = 1,                                         \
                                  .descriptorType = VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE,           \
                                  .pImageInfo = &ii};                                           \
        vkUpdateDescriptorSets(g->dev, 1, &w, 0, NULL);                                         \
    } while (0)
#define WRITE_IMG(k)                                                                            \
    do {                                                                                        \
        VkDescriptorImageInfo ii = {.imageView = img[k].view, .imageLayout = VK_IMAGE_LAYOUT_GENERAL}; \
        VkWriteDescriptorSet w = {.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, .dstSet = set, \
                                  .dstBinding = 2, .dstArrayElement = islot[k],                 \
                                  .descriptorCount = 1,                                         \
                                  .descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE,           \
                                  .pImageInfo = &ii};                                           \
        vkUpdateDescriptorSets(g->dev, 1, &w, 0, NULL);                                         \
    } while (0)
    for (uint32_t t = 0; t < 16; t += 2) WRITE_TEX(t);
    for (uint32_t k = 0; k < 4; k += 2) WRITE_IMG(k);
    begin(g);
    move(g, &target[0], VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL);
    move(g, &target[1], VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL);
    rendering(g, target, 2, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL);
    vkCmdBindPipeline(g->cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, pipe);
    vkCmdBindDescriptorSets(g->cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, layout, 0, 1, &set, 0, NULL);
    for (uint32_t t = 1; t < 16; t += 2) WRITE_TEX(t);
    for (uint32_t k = 1; k < 4; k += 2) WRITE_IMG(k);
    vkCmdDraw(g->cmd, 3, 1, 0, 0);
    vkCmdEndRendering(g->cmd);
    move(g, &target[0], VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL);
    move(g, &target[1], VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL);
    read_back(g, &target[0], 4096);
    read_back(g, &target[1], 8192);
    submit(g);
#undef WRITE_TEX
#undef WRITE_IMG

    uint32_t bad0 = 0, bad1 = 0, first = UINT32_MAX;
    for (uint32_t p = 0; p < 256; p++) {
        uint32_t t = p % 16, j = (p * 997u) % ns, k = (p / 16) % 4;
        uint8_t want[4] = {(uint8_t)(10 * (t + 1)), (uint8_t)t, (uint8_t)(255 - t), 255};
        if (j & 1) memset(want, 255, 4);
        uint32_t got1;
        memcpy(&got1, g->map + 8192 + 4 * p, 4);
        int b0 = memcmp(g->map + 4096 + 4 * p, want, 4) != 0;
        int b1 = got1 != 0xa0000000u + k;
        bad0 += b0;
        bad1 += b1;
        if ((b0 || b1) && first == UINT32_MAX) first = p;
    }
    if (bad0 || bad1) {
        const uint8_t *q = g->map + 4096 + 4 * first;
        printf("gh12 draw = WRONG: %u of 256 pixels by texture and sampler, %u by storage image, "
               "first pixel %u got %u %u %u %u\n",
               bad0, bad1, first, q[0], q[1], q[2], q[3]);
    } else {
        printf("gh12 draw = ok, 256 of 256 pixels by texture, sampler and storage image\n");
    }

    vkDestroyPipeline(g->dev, pipe, NULL);
    vkDestroyPipelineLayout(g->dev, layout, NULL);
    for (uint32_t t = 0; t < 16; t++) drop(g, &tex[t]);
    for (uint32_t k = 0; k < 4; k++) drop(g, &img[k]);
    drop(g, &target[0]);
    drop(g, &target[1]);
    for (uint32_t i = 0; i < ns; i++) vkDestroySampler(g->dev, smp[i], NULL);
    free(smp);
    free(sinfo);
    vkDestroyDescriptorPool(g->dev, dpool, NULL);
    vkDestroyDescriptorSetLayout(g->dev, dsl, NULL);
}

// GH13.
static void occlusion(struct gpu *g, VkSampleCountFlagBits samples) {
    struct image target = image(g, VK_FORMAT_R8G8B8A8_UNORM, 64, 64, 1, samples,
                                VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT);
    VkPipelineLayout layout = layout_of(g, NULL);
    struct pipe cfg = {.vs = "full.vert.spv", .fs = "flat.frag.spv", .layout = layout, .colours = 1,
                       .format = {VK_FORMAT_R8G8B8A8_UNORM}, .samples = samples};
    VkPipeline pipe = pipeline(g, &cfg);
    VkQueryPoolCreateInfo qpci = {.sType = VK_STRUCTURE_TYPE_QUERY_POOL_CREATE_INFO,
                                  .queryType = VK_QUERY_TYPE_OCCLUSION, .queryCount = 5};
    VkQueryPool qp;
    CHECK(vkCreateQueryPool(g->dev, &qpci, NULL, &qp));
    VkQueryControlFlags precise = g->precise ? VK_QUERY_CONTROL_PRECISE_BIT : 0;

    begin(g);
    vkCmdResetQueryPool(g->cmd, qp, 0, 5);
    move(g, &target, VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL);
    rendering(g, &target, 1, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL);
    vkCmdBindPipeline(g->cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, pipe);
    // One draw of 10 by 7 pixels.
    vkCmdBeginQuery(g->cmd, qp, 0, precise);
    area(g, 5, 5, 10, 7);
    vkCmdDraw(g->cmd, 3, 1, 0, 0);
    vkCmdEndQuery(g->cmd, qp, 0);
    // Two draws: 10 by 7 and 3 by 3.
    vkCmdBeginQuery(g->cmd, qp, 1, precise);
    vkCmdDraw(g->cmd, 3, 1, 0, 0);
    area(g, 30, 30, 3, 3);
    vkCmdDraw(g->cmd, 3, 1, 0, 0);
    vkCmdEndQuery(g->cmd, qp, 1);
    // Not precise, 3 by 3.
    vkCmdBeginQuery(g->cmd, qp, 2, 0);
    vkCmdDraw(g->cmd, 3, 1, 0, 0);
    vkCmdEndQuery(g->cmd, qp, 2);
    // No draw.
    vkCmdBeginQuery(g->cmd, qp, 3, precise);
    vkCmdEndQuery(g->cmd, qp, 3);
    // The whole target, so no scissor edge is inside it.
    vkCmdBeginQuery(g->cmd, qp, 4, precise);
    area(g, 0, 0, 64, 64);
    vkCmdDraw(g->cmd, 3, 1, 0, 0);
    vkCmdEndQuery(g->cmd, qp, 4);
    vkCmdEndRendering(g->cmd);
    submit(g);

    uint64_t r[5] = {0};
    CHECK(vkGetQueryPoolResults(g->dev, qp, 0, 5, sizeof r, r, sizeof r[0],
                                VK_QUERY_RESULT_64_BIT | VK_QUERY_RESULT_WAIT_BIT));
    uint64_t s = samples;
    int ok = g->precise ? (r[0] == 70 * s && r[1] == 79 * s && r[2] != 0 && r[3] == 0 && r[4] == 4096 * s)
                        : (r[0] != 0 && r[1] != 0 && r[2] != 0 && r[3] == 0 && r[4] != 0);
    printf("gh13 occlusion %d sample%s = %s: %llu, %llu, %llu (not precise), %llu, %llu; "
           "precise wants %llu, %llu, not 0, 0, %llu\n",
           (int)samples, samples == 1 ? "" : "s", ok ? "ok" : "WRONG", (unsigned long long)r[0],
           (unsigned long long)r[1], (unsigned long long)r[2], (unsigned long long)r[3],
           (unsigned long long)r[4], (unsigned long long)(70 * s), (unsigned long long)(79 * s),
           (unsigned long long)(4096 * s));

    vkDestroyQueryPool(g->dev, qp, NULL);
    vkDestroyPipeline(g->dev, pipe, NULL);
    vkDestroyPipelineLayout(g->dev, layout, NULL);
    drop(g, &target);
}

// GH14: eight attachments, and the local read of all of them.
static void attachments(struct gpu *g) {
    if (g->limits.maxColorAttachments < 8) {
        printf("gh14 eight attachments = skipped, maxColorAttachments is %u\n",
               g->limits.maxColorAttachments);
        return;
    }
    VkImageLayout lay = g->local_read ? VK_IMAGE_LAYOUT_RENDERING_LOCAL_READ_KHR
                                      : VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL;
    struct image att[8];
    VkDescriptorSetLayoutBinding b[8];
    VkDescriptorImageInfo ii[8];
    struct pipe first = {.vs = "full.vert.spv", .fs = "mrt.frag.spv", .colours = 8,
                         .samples = VK_SAMPLE_COUNT_1_BIT};
    for (uint32_t i = 0; i < 8; i++) {
        att[i] = image(g, VK_FORMAT_R8G8B8A8_UNORM, 8, 8, 1, VK_SAMPLE_COUNT_1_BIT,
                       VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_INPUT_ATTACHMENT_BIT |
                           VK_IMAGE_USAGE_TRANSFER_SRC_BIT);
        b[i] = (VkDescriptorSetLayoutBinding){.binding = i,
                                              .descriptorType = VK_DESCRIPTOR_TYPE_INPUT_ATTACHMENT,
                                              .descriptorCount = 1,
                                              .stageFlags = VK_SHADER_STAGE_FRAGMENT_BIT};
        ii[i] = (VkDescriptorImageInfo){.imageView = att[i].view, .imageLayout = lay};
        first.format[i] = VK_FORMAT_R8G8B8A8_UNORM;
    }
    VkDescriptorSetLayoutCreateInfo dslci = {.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
                                             .bindingCount = 8, .pBindings = b};
    VkDescriptorSetLayout dsl;
    CHECK(vkCreateDescriptorSetLayout(g->dev, &dslci, NULL, &dsl));
    VkDescriptorPoolSize ps = {VK_DESCRIPTOR_TYPE_INPUT_ATTACHMENT, 8};
    VkDescriptorPoolCreateInfo dpci = {.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO,
                                       .maxSets = 1, .poolSizeCount = 1, .pPoolSizes = &ps};
    VkDescriptorPool dpool;
    CHECK(vkCreateDescriptorPool(g->dev, &dpci, NULL, &dpool));
    VkDescriptorSetAllocateInfo dsai = {.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
                                        .descriptorPool = dpool, .descriptorSetCount = 1,
                                        .pSetLayouts = &dsl};
    VkDescriptorSet set;
    CHECK(vkAllocateDescriptorSets(g->dev, &dsai, &set));
    VkPipelineLayout layout = layout_of(g, &dsl);
    first.layout = layout;
    struct pipe second = first;
    second.fs = "local.frag.spv";
    VkPipeline p1 = pipeline(g, &first);
    VkPipeline p2 = VK_NULL_HANDLE;
    if (g->local_read) {
        p2 = pipeline(g, &second);
        VkWriteDescriptorSet w[8];
        for (uint32_t i = 0; i < 8; i++)
            w[i] = (VkWriteDescriptorSet){.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
                                          .dstSet = set, .dstBinding = i, .descriptorCount = 1,
                                          .descriptorType = VK_DESCRIPTOR_TYPE_INPUT_ATTACHMENT,
                                          .pImageInfo = &ii[i]};
        vkUpdateDescriptorSets(g->dev, 8, w, 0, NULL);
    }

    begin(g);
    for (uint32_t i = 0; i < 8; i++) move(g, &att[i], VK_IMAGE_LAYOUT_UNDEFINED, lay);
    rendering(g, att, 8, lay);
    vkCmdBindPipeline(g->cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, p1);
    vkCmdDraw(g->cmd, 3, 1, 0, 0);
    if (g->local_read) {
        VkMemoryBarrier mb = {.sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER,
                              .srcAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT,
                              .dstAccessMask = VK_ACCESS_INPUT_ATTACHMENT_READ_BIT};
        vkCmdPipelineBarrier(g->cmd, VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
                             VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT, VK_DEPENDENCY_BY_REGION_BIT, 1,
                             &mb, 0, NULL, 0, NULL);
        vkCmdBindPipeline(g->cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, p2);
        vkCmdBindDescriptorSets(g->cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, layout, 0, 1, &set, 0, NULL);
        vkCmdDraw(g->cmd, 3, 1, 0, 0);
    }
    vkCmdEndRendering(g->cmd);
    for (uint32_t i = 0; i < 8; i++) {
        move(g, &att[i], lay, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL);
        read_back(g, &att[i], 256 * i);
    }
    submit(g);

    uint32_t bad = 0;
    char got[64] = "", want[64] = "";
    for (uint32_t i = 0; i < 8; i++) {
        uint8_t w = g->local_read ? (uint8_t)((i + 1) + ((i + 1) % 8 + 1)) : (uint8_t)(i + 1);
        for (uint32_t k = 0; k < 256; k++) bad += g->map[256 * i + k] != w;
        snprintf(got + strlen(got), sizeof got - strlen(got), "%s%u", i ? " " : "", g->map[256 * i]);
        snprintf(want + strlen(want), sizeof want - strlen(want), "%s%u", i ? " " : "", w);
    }
    printf("gh14 eight attachments%s = %s: first bytes %s, wanted %s\n",
           g->local_read ? " with the local read of all eight" : ", no local read",
           bad ? "WRONG" : "ok", got, want);

    vkDestroyPipeline(g->dev, p1, NULL);
    if (p2) vkDestroyPipeline(g->dev, p2, NULL);
    vkDestroyPipelineLayout(g->dev, layout, NULL);
    vkDestroyDescriptorPool(g->dev, dpool, NULL);
    vkDestroyDescriptorSetLayout(g->dev, dsl, NULL);
    for (uint32_t i = 0; i < 8; i++) drop(g, &att[i]);
}

// GH14: the layer output of a vertex shader.
static void layers(struct gpu *g) {
    if (!g->out_layer) {
        printf("gh14 layer output = skipped, no shaderOutputLayer\n");
        return;
    }
    struct image target = image(g, VK_FORMAT_R8G8B8A8_UNORM, 4, 4, 2, VK_SAMPLE_COUNT_1_BIT,
                                VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT);
    VkPipelineLayout layout = layout_of(g, NULL);
    struct pipe cfg = {.vs = "full-layer.vert.spv", .fs = "flat.frag.spv", .layout = layout,
                       .colours = 1, .format = {VK_FORMAT_R8G8B8A8_UNORM},
                       .samples = VK_SAMPLE_COUNT_1_BIT};
    VkPipeline pipe = pipeline(g, &cfg);
    begin(g);
    move(g, &target, VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL);
    rendering(g, &target, 1, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL);
    vkCmdBindPipeline(g->cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, pipe);
    vkCmdDraw(g->cmd, 3, 2, 0, 0);
    vkCmdEndRendering(g->cmd);
    move(g, &target, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL);
    read_back(g, &target, 0);
    submit(g);
    uint32_t bad = 0;
    for (uint32_t l = 0; l < 2; l++)
        for (uint32_t k = 0; k < 16; k++) bad += g->map[64 * l + 4 * k] != 64 * (l + 1);
    printf("gh14 layer output = %s: layer 0 red %u, layer 1 red %u, wanted 64 and 128\n",
           bad ? "WRONG" : "ok", g->map[0], g->map[64]);
    vkDestroyPipeline(g->dev, pipe, NULL);
    vkDestroyPipelineLayout(g->dev, layout, NULL);
    drop(g, &target);
}

int main(int argc, char **argv) {
    if (argc != 3) {
        fprintf(stderr, "usage: gz21probe <drm:N|llvmpipe> <spv-dir>\n");
        return 2;
    }
    setvbuf(stdout, NULL, _IOLBF, 0);
    struct gpu g = {.spv = argv[2]};
    if (pick(&g, argv[1]) != 0) die("no such device", 0);
    device(&g);
    indexing(&g);
    occlusion(&g, VK_SAMPLE_COUNT_1_BIT);
    if (g.samples4) occlusion(&g, VK_SAMPLE_COUNT_4_BIT);
    attachments(&g);
    layers(&g);
    printf("done = yes\n");
    return 0;
}
