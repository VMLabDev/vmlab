// GZ1 of hv/docs/plans/phase-asahi/GS1-GPU.md: the host Vulkan facts that
// the AGX model depends on, measured. Not feature code: a probe whose output
// is the table of GZ1-REPORT.md.
//
//   gz1probe facts  <device> <spv-dir>   GH1 to GH5, the external memory
//                                        kinds, and GU1: guest RAM as the
//                                        apple machine backs it (a shared
//                                        memfd with transparent huge pages,
//                                        vmlab-hv-vmm apple.rs `assemble`),
//                                        imported, and a compute shader that
//                                        reads and writes it
//   gz1probe pages                       GU2: the cost of learning that the
//                                        guest wrote a page of a 64 MiB
//                                        texture set, by hash and by a write
//                                        log on the emulator's watch words
//
// <device> is `drm:<render minor>` (VK_EXT_physical_device_drm) or
// `llvmpipe`. GZ1_SIZES_MIB lists the RAM sizes of GU1 (256,2048,8192).
// Output is `key = value` lines. Exit 0 when the probe ran, whatever it
// found. Only the Vulkan loader and libc.
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <linux/memfd.h>
#include <linux/membarrier.h>
#include <linux/udmabuf.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <sys/syscall.h>
#include <time.h>
#include <unistd.h>
#include <vulkan/vulkan.h>

#define MIB (1024ull * 1024ull)

static double now_ms(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec * 1e3 + t.tv_nsec / 1e6;
}

static void die(const char *what, long code) {
    fprintf(stderr, "gz1probe: %s: %ld\n", what, code);
    exit(2);
}

// ---------------------------------------------------------------- memory

// The RAM of an apple machine: memfd_create with MFD_ALLOW_SEALING, shared,
// MADV_HUGEPAGE (vmlab-hv-vmm memory.rs `create_memfd`, apple.rs).
struct ram {
    int fd;
    uint8_t *ptr;
    uint64_t size;
};

static int ram_make(struct ram *r, uint64_t size) {
    r->fd = (int)syscall(SYS_memfd_create, "gz1-ram", MFD_CLOEXEC | MFD_ALLOW_SEALING);
    if (r->fd < 0) return -errno;
    if (ftruncate(r->fd, (off_t)size) != 0) return -errno;
    r->ptr = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_SHARED, r->fd, 0);
    if (r->ptr == MAP_FAILED) return -errno;
    madvise(r->ptr, size, MADV_HUGEPAGE);
    r->size = size;
    return 0;
}

static void ram_free(struct ram *r) {
    if (r->ptr && r->ptr != MAP_FAILED) munmap(r->ptr, r->size);
    if (r->fd >= 0) close(r->fd);
    r->ptr = NULL;
    r->fd = -1;
}

// ---------------------------------------------------------------- vulkan

struct gpu {
    VkInstance inst;
    VkPhysicalDevice phys;
    VkDevice dev;
    VkQueue queue;
    uint32_t family;
    VkPhysicalDeviceMemoryProperties mem;
    VkPhysicalDeviceProperties props;
    int has_host, has_fd, has_dmabuf, has_bda;
    VkDeviceSize host_align, max_alloc, max_buffer;
    uint32_t max_storage_range;
    VkCommandPool pool;
    VkShaderModule fill, bda;
    VkDescriptorSetLayout dsl;
    VkPipelineLayout fill_layout, bda_layout;
    VkPipeline fill_pipe, bda_pipe;
    VkDescriptorPool dpool;
    PFN_vkGetMemoryHostPointerPropertiesEXT host_props;
    PFN_vkGetMemoryFdPropertiesKHR fd_props;
};

static int has_ext(VkExtensionProperties *e, uint32_t n, const char *name) {
    for (uint32_t i = 0; i < n; i++)
        if (strcmp(e[i].extensionName, name) == 0) return 1;
    return 0;
}

static const char *WANTED[] = {
    "VK_KHR_dynamic_rendering",
    "VK_KHR_dynamic_rendering_local_read",
    "VK_EXT_rasterization_order_attachment_access",
    "VK_EXT_fragment_shader_interlock",
    "VK_KHR_fragment_shader_barycentric",
    "VK_NV_fragment_shader_barycentric",
    "VK_EXT_shader_stencil_export",
    "VK_KHR_shader_float16_int8",
    "VK_KHR_16bit_storage",
    "VK_KHR_buffer_device_address",
    "VK_EXT_external_memory_host",
    "VK_KHR_external_memory_fd",
    "VK_EXT_external_memory_dma_buf",
    "VK_EXT_map_memory_placed",
    "VK_EXT_physical_device_drm",
};

static int pick(struct gpu *g, const char *want) {
    VkApplicationInfo app = {.sType = VK_STRUCTURE_TYPE_APPLICATION_INFO,
                             .pApplicationName = "gz1probe",
                             .apiVersion = VK_API_VERSION_1_3};
    VkInstanceCreateInfo ici = {.sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
                                .pApplicationInfo = &app};
    VkResult res = vkCreateInstance(&ici, NULL, &g->inst);
    if (res != VK_SUCCESS) die("vkCreateInstance", res);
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

static void facts(struct gpu *g) {
    VkPhysicalDevice p = g->phys;
    uint32_t ne = 0;
    vkEnumerateDeviceExtensionProperties(p, NULL, &ne, NULL);
    VkExtensionProperties *e = calloc(ne ? ne : 1, sizeof *e);
    vkEnumerateDeviceExtensionProperties(p, NULL, &ne, e);

    VkPhysicalDeviceDriverProperties drv = {.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRIVER_PROPERTIES};
    VkPhysicalDeviceMaintenance3Properties m3 = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MAINTENANCE_3_PROPERTIES, .pNext = &drv};
    VkPhysicalDeviceMaintenance4Properties m4 = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MAINTENANCE_4_PROPERTIES, .pNext = &m3};
    VkPhysicalDeviceExternalMemoryHostPropertiesEXT hostp = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_EXTERNAL_MEMORY_HOST_PROPERTIES_EXT, .pNext = &m4};
    VkPhysicalDeviceProperties2 p2 = {.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2,
                                      .pNext = has_ext(e, ne, "VK_EXT_external_memory_host")
                                                   ? (void *)&hostp
                                                   : (void *)&m4};
    vkGetPhysicalDeviceProperties2(p, &p2);
    g->props = p2.properties;
    VkPhysicalDeviceProperties *pr = &p2.properties;
    printf("device = %s\n", pr->deviceName);
    printf("driver = %s\n", drv.driverName);
    printf("driver_info = %s\n", drv.driverInfo);
    printf("api = %u.%u.%u\n", VK_API_VERSION_MAJOR(pr->apiVersion),
           VK_API_VERSION_MINOR(pr->apiVersion), VK_API_VERSION_PATCH(pr->apiVersion));
    printf("conformance = %u.%u.%u.%u\n", drv.conformanceVersion.major,
           drv.conformanceVersion.minor, drv.conformanceVersion.subminor,
           drv.conformanceVersion.patch);
    for (size_t i = 0; i < sizeof WANTED / sizeof *WANTED; i++)
        printf("ext %s = %s\n", WANTED[i], has_ext(e, ne, WANTED[i]) ? "yes" : "no");

    int is14 = pr->apiVersion >= VK_API_VERSION_1_4;
    int local_read = has_ext(e, ne, "VK_KHR_dynamic_rendering_local_read") || is14;
    int bary = has_ext(e, ne, "VK_KHR_fragment_shader_barycentric");
    VkPhysicalDeviceDynamicRenderingLocalReadFeaturesKHR lr = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DYNAMIC_RENDERING_LOCAL_READ_FEATURES_KHR};
    VkPhysicalDeviceFragmentShaderBarycentricFeaturesKHR bf = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FRAGMENT_SHADER_BARYCENTRIC_FEATURES_KHR};
    VkPhysicalDeviceVulkan13Features f13 = {.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES};
    VkPhysicalDeviceVulkan12Features f12 = {.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES,
                                            .pNext = &f13};
    VkPhysicalDeviceVulkan11Features f11 = {.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_1_FEATURES,
                                            .pNext = &f12};
    void **tail = &f13.pNext;
    if (local_read) { *tail = &lr; tail = &lr.pNext; }
    if (bary) { *tail = &bf; tail = &bf.pNext; }
    VkPhysicalDeviceFeatures2 f2 = {.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2, .pNext = &f11};
    vkGetPhysicalDeviceFeatures2(p, &f2);
    printf("feature dynamicRendering = %u\n", f13.dynamicRendering);
    printf("feature synchronization2 = %u\n", f13.synchronization2);
    printf("feature dynamicRenderingLocalRead = %u\n", local_read ? lr.dynamicRenderingLocalRead : 0);
    printf("feature fragmentShaderBarycentric = %u\n", bary ? bf.fragmentShaderBarycentric : 0);
    printf("feature shaderInt16 = %u\n", f2.features.shaderInt16);
    printf("feature shaderInt64 = %u\n", f2.features.shaderInt64);
    printf("feature shaderFloat16 = %u\n", f12.shaderFloat16);
    printf("feature shaderInt8 = %u\n", f12.shaderInt8);
    printf("feature storageBuffer16BitAccess = %u\n", f11.storageBuffer16BitAccess);
    printf("feature sampleRateShading = %u\n", f2.features.sampleRateShading);
    printf("feature fragmentStoresAndAtomics = %u\n", f2.features.fragmentStoresAndAtomics);
    printf("feature bufferDeviceAddress = %u\n", f12.bufferDeviceAddress);
    printf("feature textureCompressionBC = %u\n", f2.features.textureCompressionBC);
    printf("feature textureCompressionETC2 = %u\n", f2.features.textureCompressionETC2);
    printf("limit maxStorageBufferRange = %u\n", pr->limits.maxStorageBufferRange);
    printf("limit maxMemoryAllocationSize = %llu\n", (unsigned long long)m3.maxMemoryAllocationSize);
    printf("limit maxBufferSize = %llu\n", (unsigned long long)m4.maxBufferSize);
    printf("limit minImportedHostPointerAlignment = %llu\n",
           (unsigned long long)hostp.minImportedHostPointerAlignment);

    g->has_host = has_ext(e, ne, "VK_EXT_external_memory_host");
    g->has_fd = has_ext(e, ne, "VK_KHR_external_memory_fd");
    g->has_dmabuf = g->has_fd && has_ext(e, ne, "VK_EXT_external_memory_dma_buf");
    g->has_bda = f12.bufferDeviceAddress;
    g->host_align = hostp.minImportedHostPointerAlignment;
    g->max_alloc = m3.maxMemoryAllocationSize;
    g->max_buffer = m4.maxBufferSize;
    g->max_storage_range = pr->limits.maxStorageBufferRange;

    // What the driver says of each external handle kind for a storage buffer.
    static const struct { VkExternalMemoryHandleTypeFlagBits t; const char *n; } kinds[] = {
        {VK_EXTERNAL_MEMORY_HANDLE_TYPE_HOST_ALLOCATION_BIT_EXT, "host_allocation"},
        {VK_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_FD_BIT, "opaque_fd"},
        {VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT, "dma_buf"},
    };
    for (size_t i = 0; i < 3; i++) {
        VkPhysicalDeviceExternalBufferInfo bi = {
            .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_EXTERNAL_BUFFER_INFO,
            .usage = VK_BUFFER_USAGE_STORAGE_BUFFER_BIT,
            .handleType = kinds[i].t};
        VkExternalBufferProperties bp = {.sType = VK_STRUCTURE_TYPE_EXTERNAL_BUFFER_PROPERTIES};
        vkGetPhysicalDeviceExternalBufferProperties(p, &bi, &bp);
        VkExternalMemoryFeatureFlags f = bp.externalMemoryProperties.externalMemoryFeatures;
        printf("external %s = importable %d, exportable %d, dedicated-only %d\n", kinds[i].n,
               !!(f & VK_EXTERNAL_MEMORY_FEATURE_IMPORTABLE_BIT),
               !!(f & VK_EXTERNAL_MEMORY_FEATURE_EXPORTABLE_BIT),
               !!(f & VK_EXTERNAL_MEMORY_FEATURE_DEDICATED_ONLY_BIT));
    }
    vkGetPhysicalDeviceMemoryProperties(p, &g->mem);
    for (uint32_t i = 0; i < g->mem.memoryTypeCount; i++) {
        VkMemoryPropertyFlags f = g->mem.memoryTypes[i].propertyFlags;
        printf("memory type %u = heap %u%s%s%s%s\n", i, g->mem.memoryTypes[i].heapIndex,
               f & VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT ? " device-local" : "",
               f & VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT ? " host-visible" : "",
               f & VK_MEMORY_PROPERTY_HOST_COHERENT_BIT ? " host-coherent" : "",
               f & VK_MEMORY_PROPERTY_HOST_CACHED_BIT ? " host-cached" : "");
    }
    free(e);
}

static VkShaderModule load_spv(struct gpu *g, const char *dir, const char *name) {
    char path[4096];
    snprintf(path, sizeof path, "%s/%s", dir, name);
    FILE *f = fopen(path, "rb");
    if (!f) die(path, errno);
    fseek(f, 0, SEEK_END);
    long n = ftell(f);
    fseek(f, 0, SEEK_SET);
    uint32_t *code = malloc((size_t)n);
    if (fread(code, 1, (size_t)n, f) != (size_t)n) die("read spv", n);
    fclose(f);
    VkShaderModuleCreateInfo ci = {.sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
                                   .codeSize = (size_t)n, .pCode = code};
    VkShaderModule m;
    VkResult res = vkCreateShaderModule(g->dev, &ci, NULL, &m);
    free(code);
    if (res != VK_SUCCESS) die("vkCreateShaderModule", res);
    return m;
}

static VkPipeline compute_pipe(struct gpu *g, VkShaderModule m, VkPipelineLayout l) {
    VkComputePipelineCreateInfo ci = {
        .sType = VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO,
        .stage = {.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
                  .stage = VK_SHADER_STAGE_COMPUTE_BIT, .module = m, .pName = "main"},
        .layout = l};
    VkPipeline pipe;
    VkResult res = vkCreateComputePipelines(g->dev, VK_NULL_HANDLE, 1, &ci, NULL, &pipe);
    if (res != VK_SUCCESS) die("vkCreateComputePipelines", res);
    return pipe;
}

static void device(struct gpu *g, const char *spv) {
    uint32_t nq = 0;
    vkGetPhysicalDeviceQueueFamilyProperties(g->phys, &nq, NULL);
    VkQueueFamilyProperties *q = calloc(nq, sizeof *q);
    vkGetPhysicalDeviceQueueFamilyProperties(g->phys, &nq, q);
    g->family = UINT32_MAX;
    for (uint32_t i = 0; i < nq && g->family == UINT32_MAX; i++)
        if (q[i].queueFlags & VK_QUEUE_COMPUTE_BIT) g->family = i;
    free(q);
    if (g->family == UINT32_MAX) die("no compute queue", 0);
    const char *exts[4];
    uint32_t n = 0;
    if (g->has_host) exts[n++] = "VK_EXT_external_memory_host";
    if (g->has_fd) exts[n++] = "VK_KHR_external_memory_fd";
    if (g->has_dmabuf) exts[n++] = "VK_EXT_external_memory_dma_buf";
    float prio = 1.0f;
    VkDeviceQueueCreateInfo qci = {.sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,
                                   .queueFamilyIndex = g->family, .queueCount = 1,
                                   .pQueuePriorities = &prio};
    VkPhysicalDeviceVulkan12Features f12 = {.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES,
                                            .bufferDeviceAddress = (VkBool32)g->has_bda};
    VkDeviceCreateInfo dci = {.sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO, .pNext = &f12,
                              .queueCreateInfoCount = 1, .pQueueCreateInfos = &qci,
                              .enabledExtensionCount = n, .ppEnabledExtensionNames = exts};
    VkResult res = vkCreateDevice(g->phys, &dci, NULL, &g->dev);
    if (res != VK_SUCCESS) die("vkCreateDevice", res);
    vkGetDeviceQueue(g->dev, g->family, 0, &g->queue);
    g->host_props = (PFN_vkGetMemoryHostPointerPropertiesEXT)vkGetDeviceProcAddr(
        g->dev, "vkGetMemoryHostPointerPropertiesEXT");
    g->fd_props = (PFN_vkGetMemoryFdPropertiesKHR)vkGetDeviceProcAddr(g->dev, "vkGetMemoryFdPropertiesKHR");

    VkCommandPoolCreateInfo pci = {.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
                                   .flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT,
                                   .queueFamilyIndex = g->family};
    vkCreateCommandPool(g->dev, &pci, NULL, &g->pool);

    VkDescriptorSetLayoutBinding b = {.binding = 0, .descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
                                      .descriptorCount = 1, .stageFlags = VK_SHADER_STAGE_COMPUTE_BIT};
    VkDescriptorSetLayoutCreateInfo dl = {.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
                                          .bindingCount = 1, .pBindings = &b};
    vkCreateDescriptorSetLayout(g->dev, &dl, NULL, &g->dsl);
    VkPushConstantRange fill_pc = {VK_SHADER_STAGE_COMPUTE_BIT, 0, 12};
    VkPipelineLayoutCreateInfo fl = {.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
                                     .setLayoutCount = 1, .pSetLayouts = &g->dsl,
                                     .pushConstantRangeCount = 1, .pPushConstantRanges = &fill_pc};
    vkCreatePipelineLayout(g->dev, &fl, NULL, &g->fill_layout);
    g->fill = load_spv(g, spv, "fill.spv");
    g->fill_pipe = compute_pipe(g, g->fill, g->fill_layout);
    if (g->has_bda) {
        VkPushConstantRange bda_pc = {VK_SHADER_STAGE_COMPUTE_BIT, 0, 20};
        VkPipelineLayoutCreateInfo bl = {.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
                                         .pushConstantRangeCount = 1, .pPushConstantRanges = &bda_pc};
        vkCreatePipelineLayout(g->dev, &bl, NULL, &g->bda_layout);
        g->bda = load_spv(g, spv, "bda.spv");
        g->bda_pipe = compute_pipe(g, g->bda, g->bda_layout);
    }
    VkDescriptorPoolSize ps = {VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 64};
    VkDescriptorPoolCreateInfo dpi = {.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO,
                                      .flags = VK_DESCRIPTOR_POOL_CREATE_FREE_DESCRIPTOR_SET_BIT,
                                      .maxSets = 64, .poolSizeCount = 1, .pPoolSizes = &ps};
    vkCreateDescriptorPool(g->dev, &dpi, NULL, &g->dpool);
}

// One dispatch of `count` words; `push` is the push constant block.
static VkResult run(struct gpu *g, VkPipeline pipe, VkPipelineLayout layout, VkDescriptorSet set,
                    const void *push, uint32_t push_size, uint32_t count) {
    VkCommandBufferAllocateInfo ai = {.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
                                      .commandPool = g->pool, .level = VK_COMMAND_BUFFER_LEVEL_PRIMARY,
                                      .commandBufferCount = 1};
    VkCommandBuffer cb;
    vkAllocateCommandBuffers(g->dev, &ai, &cb);
    VkCommandBufferBeginInfo bi = {.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
                                   .flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT};
    vkBeginCommandBuffer(cb, &bi);
    // The host wrote the source before the submit, which makes it visible.
    vkCmdBindPipeline(cb, VK_PIPELINE_BIND_POINT_COMPUTE, pipe);
    if (set) vkCmdBindDescriptorSets(cb, VK_PIPELINE_BIND_POINT_COMPUTE, layout, 0, 1, &set, 0, NULL);
    vkCmdPushConstants(cb, layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, push_size, push);
    vkCmdDispatch(cb, (count + 63) / 64, 1, 1);
    VkMemoryBarrier mb = {.sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER,
                          .srcAccessMask = VK_ACCESS_SHADER_WRITE_BIT,
                          .dstAccessMask = VK_ACCESS_HOST_READ_BIT};
    vkCmdPipelineBarrier(cb, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, VK_PIPELINE_STAGE_HOST_BIT, 0, 1, &mb,
                         0, NULL, 0, NULL);
    vkEndCommandBuffer(cb);
    VkFenceCreateInfo fi = {.sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};
    VkFence fence;
    vkCreateFence(g->dev, &fi, NULL, &fence);
    VkSubmitInfo si = {.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO, .commandBufferCount = 1,
                       .pCommandBuffers = &cb};
    VkResult res = vkQueueSubmit(g->queue, 1, &si, fence);
    if (res == VK_SUCCESS) res = vkWaitForFences(g->dev, 1, &fence, VK_TRUE, UINT64_MAX);
    vkDestroyFence(g->dev, fence, NULL);
    vkFreeCommandBuffers(g->dev, g->pool, 1, &cb);
    return res;
}

#define WORDS 65536u /* 256 KiB of each test region */

static void pattern(uint32_t *w, uint32_t seed) {
    for (uint32_t i = 0; i < WORDS; i++) w[i] = (i + seed) * 2654435761u;
}

static int check(const uint32_t *dst, uint32_t seed) {
    for (uint32_t i = 0; i < WORDS; i++)
        if (dst[i] != (((i + seed) * 2654435761u) ^ 0xa5a5a5a5u)) return 0;
    return 1;
}

// The guest RAM in `r`, imported as `mem` of `size`: the shader reads what
// the host wrote through its own mapping, the host reads what the shader
// wrote, twice, with a new pattern between, and with no copy or re-import.
static void coherence(struct gpu *g, const char *tag, struct ram *r, VkDeviceMemory mem,
                      VkExternalMemoryHandleTypeFlagBits kind) {
    VkDeviceSize range = r->size;
    if (range > g->max_storage_range) range = g->max_storage_range & ~(VkDeviceSize)0xffff;
    VkExternalMemoryBufferCreateInfo ext = {.sType = VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_BUFFER_CREATE_INFO,
                                            .handleTypes = kind};
    VkBufferCreateInfo bci = {.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO, .pNext = &ext,
                              .size = range, .usage = VK_BUFFER_USAGE_STORAGE_BUFFER_BIT,
                              .sharingMode = VK_SHARING_MODE_EXCLUSIVE};
    VkBuffer buf;
    VkResult res = vkCreateBuffer(g->dev, &bci, NULL, &buf);
    if (res == VK_SUCCESS) res = vkBindBufferMemory(g->dev, buf, mem, 0);
    if (res != VK_SUCCESS) {
        printf("%s descriptor = bind failed %d\n", tag, res);
    } else {
        VkDescriptorSetAllocateInfo dai = {.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
                                           .descriptorPool = g->dpool, .descriptorSetCount = 1,
                                           .pSetLayouts = &g->dsl};
        VkDescriptorSet set;
        vkAllocateDescriptorSets(g->dev, &dai, &set);
        VkDescriptorBufferInfo dbi = {buf, 0, range};
        VkWriteDescriptorSet w = {.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, .dstSet = set,
                                  .descriptorCount = 1,
                                  .descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, .pBufferInfo = &dbi};
        vkUpdateDescriptorSets(g->dev, 1, &w, 0, NULL);
        // The last two regions of the descriptor's range.
        uint32_t src = (uint32_t)(range / 4) - 2 * WORDS, dst = src + WORDS;
        uint32_t *ws = (uint32_t *)r->ptr;
        int pass = 1;
        for (uint32_t round = 0; round < 2; round++) {
            pattern(ws + src, round * 7 + 1);
            memset(ws + dst, 0, WORDS * 4);
            uint32_t pc[3] = {src, dst, WORDS};
            VkResult rr = run(g, g->fill_pipe, g->fill_layout, set, pc, sizeof pc, WORDS);
            pass &= rr == VK_SUCCESS && check(ws + dst, round * 7 + 1);
        }
        printf("%s descriptor = %s (range %llu MiB)\n", tag, pass ? "pass" : "FAIL",
               (unsigned long long)(range / MIB));
        vkFreeDescriptorSets(g->dev, g->dpool, 1, &set);
    }
    vkDestroyBuffer(g->dev, buf, NULL);

    if (!g->has_bda) return;
    // The whole RAM as one buffer with a device address: the shader reaches
    // its last bytes through base + offset.
    // A buffer is at most maxBufferSize: past that, a second buffer bound at
    // the top of the RAM reaches its last bytes.
    VkDeviceSize whole = r->size <= g->max_buffer ? r->size : (g->max_buffer & ~(VkDeviceSize)0xffff);
    VkDeviceSize at[2] = {0, r->size - whole};
    for (int k = 0; k < (at[1] ? 2 : 1); k++) {
        bci.size = whole;
        bci.usage = VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT;
        res = vkCreateBuffer(g->dev, &bci, NULL, &buf);
        if (res == VK_SUCCESS) res = vkBindBufferMemory(g->dev, buf, mem, at[k]);
        if (res != VK_SUCCESS) {
            printf("%s device_address = bind failed %d\n", tag, res);
        } else {
            VkBufferDeviceAddressInfo dai = {.sType = VK_STRUCTURE_TYPE_BUFFER_DEVICE_ADDRESS_INFO, .buffer = buf};
            VkDeviceAddress base = vkGetBufferDeviceAddress(g->dev, &dai);
            uint64_t src = whole - 2ull * WORDS * 4, dst = src + WORDS * 4ull;
            uint8_t *host = r->ptr + at[k];
            int pass = 1;
            for (uint32_t round = 0; round < 2; round++) {
                pattern((uint32_t *)(host + src), round * 5 + 3);
                memset(host + dst, 0, WORDS * 4);
                struct __attribute__((packed)) { uint64_t s, d; uint32_t n; } pc = {base + src, base + dst, WORDS};
                VkResult rr = run(g, g->bda_pipe, g->bda_layout, VK_NULL_HANDLE, &pc, sizeof pc, WORDS);
                pass &= rr == VK_SUCCESS && check((uint32_t *)(host + dst), round * 5 + 3);
            }
            printf("%s device_address = %s (buffer %llu MiB at %llu MiB, tested to %llu MiB)\n", tag,
                   pass ? "pass" : "FAIL", (unsigned long long)(whole / MIB),
                   (unsigned long long)(at[k] / MIB), (unsigned long long)((at[k] + whole) / MIB));
        }
        vkDestroyBuffer(g->dev, buf, NULL);
    }
}

// A memory type of `bits` that a storage buffer of `kind` also takes.
static int type_for(struct gpu *g, uint32_t bits, VkExternalMemoryHandleTypeFlagBits kind, uint64_t size) {
    VkExternalMemoryBufferCreateInfo ext = {.sType = VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_BUFFER_CREATE_INFO,
                                            .handleTypes = kind};
    VkBufferCreateInfo bci = {.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO, .pNext = &ext,
                              .size = size < g->max_storage_range ? size : g->max_storage_range,
                              .usage = VK_BUFFER_USAGE_STORAGE_BUFFER_BIT};
    VkBuffer buf;
    if (vkCreateBuffer(g->dev, &bci, NULL, &buf) != VK_SUCCESS) return -1;
    VkMemoryRequirements req;
    vkGetBufferMemoryRequirements(g->dev, buf, &req);
    vkDestroyBuffer(g->dev, buf, NULL);
    bits &= req.memoryTypeBits;
    for (uint32_t i = 0; i < g->mem.memoryTypeCount; i++)
        if (bits & (1u << i)) return (int)i;
    return -1;
}

static VkResult import_mem(struct gpu *g, uint32_t type, uint64_t size, void *import, VkDeviceMemory *mem,
                           double *ms) {
    VkMemoryAllocateFlagsInfo flags = {.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_FLAGS_INFO,
                                       .flags = g->has_bda ? VK_MEMORY_ALLOCATE_DEVICE_ADDRESS_BIT : 0};
    ((VkBaseOutStructure *)import)->pNext = (VkBaseOutStructure *)&flags;
    VkMemoryAllocateInfo ai = {.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, .pNext = import,
                               .allocationSize = size, .memoryTypeIndex = type};
    double t = now_ms();
    VkResult res = vkAllocateMemory(g->dev, &ai, NULL, mem);
    *ms = now_ms() - t;
    return res;
}

static void gu1(struct gpu *g, uint64_t size) {
    char tag[64];
    struct ram r = {.fd = -1};
    int e = ram_make(&r, size);
    if (e) { printf("ram %llu MiB = memfd failed %d\n", (unsigned long long)(size / MIB), e); return; }
    // Fault it in, as a running guest has, so the import time is the
    // driver's and not the first touch.
    double t = now_ms();
    for (uint64_t o = 0; o < size; o += 4096) r.ptr[o] = 1;
    printf("ram %llu MiB = touched in %.0f ms\n", (unsigned long long)(size / MIB), now_ms() - t);

    // A: VK_EXT_external_memory_host on the mapping.
    snprintf(tag, sizeof tag, "gu1 host_pointer %lluMiB", (unsigned long long)(size / MIB));
    if (!g->has_host) {
        printf("%s = no extension\n", tag);
    } else {
        VkMemoryHostPointerPropertiesEXT hp = {.sType = VK_STRUCTURE_TYPE_MEMORY_HOST_POINTER_PROPERTIES_EXT};
        VkResult res = g->host_props(g->dev, VK_EXTERNAL_MEMORY_HANDLE_TYPE_HOST_ALLOCATION_BIT_EXT, r.ptr, &hp);
        int type = res == VK_SUCCESS
                       ? type_for(g, hp.memoryTypeBits, VK_EXTERNAL_MEMORY_HANDLE_TYPE_HOST_ALLOCATION_BIT_EXT, size)
                       : -1;
        printf("%s properties = %d, type bits 0x%x, chosen %d\n", tag, res, hp.memoryTypeBits, type);
        if (type >= 0) {
            VkImportMemoryHostPointerInfoEXT imp = {
                .sType = VK_STRUCTURE_TYPE_IMPORT_MEMORY_HOST_POINTER_INFO_EXT,
                .handleType = VK_EXTERNAL_MEMORY_HANDLE_TYPE_HOST_ALLOCATION_BIT_EXT, .pHostPointer = r.ptr};
            VkDeviceMemory mem;
            double ms;
            res = import_mem(g, (uint32_t)type, size, &imp, &mem, &ms);
            printf("%s import = %d in %.1f ms\n", tag, res, ms);
            if (res == VK_SUCCESS) {
                coherence(g, tag, &r, mem, VK_EXTERNAL_MEMORY_HANDLE_TYPE_HOST_ALLOCATION_BIT_EXT);
                t = now_ms();
                vkFreeMemory(g->dev, mem, NULL);
                printf("%s free = %.1f ms\n", tag, now_ms() - t);
            }
        }
    }

    // A control for A: anonymous private memory of the same size, which is
    // not how vmlab-hv backs the apple machine's RAM.
    snprintf(tag, sizeof tag, "gu1 control anonymous %lluMiB", (unsigned long long)(size / MIB));
    if (g->has_host && size <= 256 * MIB) {
        void *anon = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        if (anon != MAP_FAILED) {
            memset(anon, 1, size);
            VkMemoryHostPointerPropertiesEXT hp = {.sType = VK_STRUCTURE_TYPE_MEMORY_HOST_POINTER_PROPERTIES_EXT};
            VkResult res = g->host_props(g->dev, VK_EXTERNAL_MEMORY_HANDLE_TYPE_HOST_ALLOCATION_BIT_EXT, anon, &hp);
            int type = res == VK_SUCCESS
                           ? type_for(g, hp.memoryTypeBits, VK_EXTERNAL_MEMORY_HANDLE_TYPE_HOST_ALLOCATION_BIT_EXT, size)
                           : -1;
            VkImportMemoryHostPointerInfoEXT imp = {
                .sType = VK_STRUCTURE_TYPE_IMPORT_MEMORY_HOST_POINTER_INFO_EXT,
                .handleType = VK_EXTERNAL_MEMORY_HANDLE_TYPE_HOST_ALLOCATION_BIT_EXT, .pHostPointer = anon};
            VkDeviceMemory mem;
            double ms = 0;
            res = type < 0 ? VK_ERROR_FORMAT_NOT_SUPPORTED : import_mem(g, (uint32_t)type, size, &imp, &mem, &ms);
            printf("%s import = %d in %.1f ms\n", tag, res, ms);
            if (res == VK_SUCCESS) vkFreeMemory(g->dev, mem, NULL);
            munmap(anon, size);
        }
    }

    // B: the memfd itself as an opaque fd.
    snprintf(tag, sizeof tag, "gu1 opaque_fd %lluMiB", (unsigned long long)(size / MIB));
    if (!g->has_fd) {
        printf("%s = no extension\n", tag);
    } else {
        int type = type_for(g, ~0u, VK_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_FD_BIT, size);
        int fd = dup(r.fd);
        VkImportMemoryFdInfoKHR imp = {.sType = VK_STRUCTURE_TYPE_IMPORT_MEMORY_FD_INFO_KHR,
                                       .handleType = VK_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_FD_BIT, .fd = fd};
        VkDeviceMemory mem;
        double ms;
        VkResult res = type < 0 ? VK_ERROR_FORMAT_NOT_SUPPORTED : import_mem(g, (uint32_t)type, size, &imp, &mem, &ms);
        printf("%s import = %d (type %d)\n", tag, res, type);
        if (res == VK_SUCCESS) {
            coherence(g, tag, &r, mem, VK_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_FD_BIT);
            vkFreeMemory(g->dev, mem, NULL);
        } else {
            close(fd);
        }
    }

    // C: the memfd as a dma-buf through udmabuf, which needs F_SEAL_SHRINK.
    snprintf(tag, sizeof tag, "gu1 udmabuf %lluMiB", (unsigned long long)(size / MIB));
    int u = open("/dev/udmabuf", O_RDWR | O_CLOEXEC);
    if (!g->has_dmabuf) {
        printf("%s = no extension\n", tag);
    } else if (u < 0) {
        printf("%s = /dev/udmabuf: errno %d\n", tag, errno);
    } else {
        int sealed = fcntl(r.fd, F_ADD_SEALS, F_SEAL_SHRINK);
        struct udmabuf_create c = {.memfd = (uint32_t)r.fd, .flags = UDMABUF_FLAGS_CLOEXEC, .offset = 0,
                                   .size = size};
        t = now_ms();
        int dmabuf = sealed == 0 ? ioctl(u, UDMABUF_CREATE, &c) : -1;
        double ums = now_ms() - t;
        printf("%s create = %s in %.1f ms\n", tag, dmabuf >= 0 ? "ok" : strerror(errno), ums);
        if (dmabuf >= 0) {
            VkMemoryFdPropertiesKHR fp = {.sType = VK_STRUCTURE_TYPE_MEMORY_FD_PROPERTIES_KHR};
            VkResult res = g->fd_props(g->dev, VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT, dmabuf, &fp);
            int type = res == VK_SUCCESS
                           ? type_for(g, fp.memoryTypeBits, VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT, size)
                           : -1;
            printf("%s properties = %d, type bits 0x%x, chosen %d\n", tag, res, fp.memoryTypeBits, type);
            VkImportMemoryFdInfoKHR imp = {.sType = VK_STRUCTURE_TYPE_IMPORT_MEMORY_FD_INFO_KHR,
                                           .handleType = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT,
                                           .fd = dmabuf};
            VkDeviceMemory mem;
            double ms = 0;
            res = type < 0 ? VK_ERROR_FORMAT_NOT_SUPPORTED : import_mem(g, (uint32_t)type, size, &imp, &mem, &ms);
            printf("%s import = %d in %.1f ms\n", tag, res, ms);
            if (res == VK_SUCCESS) {
                coherence(g, tag, &r, mem, VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT);
                vkFreeMemory(g->dev, mem, NULL);
            } else {
                close(dmabuf);
            }
        }
        close(u);
    }
    ram_free(&r);
}

static int cmd_facts(const char *want, const char *spv) {
    struct gpu g = {0};
    if (pick(&g, want) != 0) {
        printf("device %s = not found\n", want);
        return 1;
    }
    facts(&g);
    device(&g, spv);
    const char *sizes = getenv("GZ1_SIZES_MIB");
    char buf[256];
    snprintf(buf, sizeof buf, "%s", sizes && *sizes ? sizes : "256,2048,8192");
    for (char *s = strtok(buf, ","); s; s = strtok(NULL, ",")) gu1(&g, strtoull(s, NULL, 10) * MIB);
    vkDeviceWaitIdle(g.dev);
    vkDestroyDevice(g.dev, NULL);
    vkDestroyInstance(g.inst, NULL);
    return 0;
}

// ---------------------------------------------------------------- GU2

#define SET (64 * MIB)
#define RUNS 15

static int cmp_d(const void *a, const void *b) {
    double x = *(const double *)a, y = *(const double *)b;
    return (x > y) - (x < y);
}

static double median(double *v) {
    qsort(v, RUNS, sizeof *v, cmp_d);
    return v[RUNS / 2];
}

// A 64-bit hash of one page, four lanes so that it is not one chain of
// multiplies. Any hash of this speed class would do: the question is the
// cost of reading the bytes.
static uint64_t page_hash(const uint64_t *w, size_t words) {
    uint64_t a = 1, b = 2, c = 3, d = 4;
    const uint64_t k = 0x9e3779b97f4a7c15ull;
    for (size_t i = 0; i < words; i += 4) {
        a = (a ^ w[i]) * k;
        b = (b ^ w[i + 1]) * k;
        c = (c ^ w[i + 2]) * k;
        d = (d ^ w[i + 3]) * k;
    }
    return a ^ (b >> 1) ^ (c >> 2) ^ (d >> 3);
}

static volatile uint64_t sink;

static int cmd_pages(void) {
    struct ram r = {.fd = -1};
    if (ram_make(&r, SET) != 0) die("memfd", errno);
    uint64_t *w = (uint64_t *)r.ptr;
    size_t nw = SET / 8;
    for (size_t i = 0; i < nw; i++) w[i] = i * 0x9e3779b97f4a7c15ull;
    uint8_t *shadow = malloc(SET);
    memcpy(shadow, r.ptr, SET);
    double v[RUNS];

    // 1. Hash every page at each use, by 16 KiB (the guest's page) and 4 KiB.
    for (int page = 4096; page <= 16384; page *= 4) {
        uint64_t *hashes = calloc(SET / (size_t)page, 8);
        for (int k = 0; k < RUNS; k++) {
            double t = now_ms();
            for (size_t p = 0; p < SET / (size_t)page; p++)
                hashes[p] = page_hash(w + p * ((size_t)page / 8), (size_t)page / 8);
            v[k] = now_ms() - t;
            sink += hashes[0];
        }
        double m = median(v);
        printf("gu2 hash %d B pages = %.2f ms per 64 MiB (%.1f GB/s)\n", page, m, SET / m / 1e6);
        free(hashes);
    }
    // 2. Compare with a shadow copy at each use.
    for (int k = 0; k < RUNS; k++) {
        double t = now_ms();
        size_t changed = 0;
        for (size_t p = 0; p < SET / 16384; p++)
            changed += memcmp(r.ptr + p * 16384, shadow + p * 16384, 16384) != 0;
        v[k] = now_ms() - t;
        sink += changed;
    }
    printf("gu2 shadow compare = %.2f ms per 64 MiB, plus a 64 MiB copy kept\n", median(v));

    // 3. The write log on the emulator's watch words (guest_bus.rs, card
    // S3): every store already reads the watch word of its 4 KiB page after
    // its write. A watched texture page has an odd word; the first store to
    // it makes it even and marks the page, and later stores pay nothing new.
    size_t pages = SET / 4096;
    _Atomic uint32_t *watch = calloc(pages, sizeof *watch);
    uint8_t *dirty = calloc(pages, 1);
    // 3a. A guest writing the whole set with 8-byte stores, no page watched,
    // the load and the test of the word as the emulator's store does them.
    for (int k = 0; k < RUNS; k++) {
        double t = now_ms();
        for (size_t i = 0; i < nw; i++) {
            w[i] = i ^ (uint64_t)k;
            if (atomic_load_explicit(&watch[(i * 8) >> 12], memory_order_relaxed) & 1) dirty[(i * 8) >> 12] = 1;
        }
        v[k] = now_ms() - t;
    }
    double base = median(v);
    printf("gu2 store loop, no page watched = %.2f ms per 64 MiB of 8-byte stores\n", base);
    // 3b. The same with every page armed before each pass: the first store
    // to each page takes the slow path once.
    double arm[RUNS];
    for (int k = 0; k < RUNS; k++) {
        double t0 = now_ms();
        for (size_t p = 0; p < pages; p++) atomic_fetch_add_explicit(&watch[p], 1, memory_order_seq_cst);
        arm[k] = now_ms() - t0;
        double t = now_ms();
        for (size_t i = 0; i < nw; i++) {
            w[i] = i ^ (uint64_t)k;
            size_t p = (i * 8) >> 12;
            uint32_t now = atomic_load_explicit(&watch[p], memory_order_relaxed);
            if (now & 1) {
                if (atomic_compare_exchange_strong(&watch[p], &now, now + 1)) dirty[p] = 1;
            }
        }
        v[k] = now_ms() - t;
    }
    double armed = median(v);
    printf("gu2 store loop, every page armed = %.2f ms (+%.2f ms, %.1f ns per armed page of %zu)\n", armed,
           armed - base, (armed - base) * 1e6 / (double)pages, pages);
    printf("gu2 arm %zu watch words = %.3f ms\n", pages, median(arm));
    // 3c. The barrier that makes an armed word visible to the other CPU
    // threads before the model reads the pages (the translator's
    // membarrier of guest_bus.rs).
    if (syscall(SYS_membarrier, MEMBARRIER_CMD_REGISTER_PRIVATE_EXPEDITED, 0, 0) == 0) {
        for (int k = 0; k < RUNS; k++) {
            double t = now_ms();
            syscall(SYS_membarrier, MEMBARRIER_CMD_PRIVATE_EXPEDITED, 0, 0);
            v[k] = (now_ms() - t) * 1e3;
        }
        printf("gu2 membarrier = %.1f us (no other thread runs)\n", median(v));
    }
    size_t marked = 0;
    for (size_t p = 0; p < pages; p++) marked += dirty[p];
    printf("gu2 pages marked = %zu of %zu\n", marked, pages);
    free(watch);
    free(dirty);
    free(shadow);
    ram_free(&r);
    return 0;
}

int main(int argc, char **argv) {
    setvbuf(stdout, NULL, _IOLBF, 0);
    if (argc == 4 && strcmp(argv[1], "facts") == 0) return cmd_facts(argv[2], argv[3]);
    if (argc == 2 && strcmp(argv[1], "pages") == 0) return cmd_pages();
    fprintf(stderr, "usage: gz1probe facts <drm:MINOR|llvmpipe> <spv-dir> | gz1probe pages\n");
    return 2;
}
