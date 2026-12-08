// GZ13 of hv/docs/plans/phase-asahi/GS1-GPU.md: the host Vulkan facts that
// the compute stage (GS2) depends on, measured. Not feature code: a probe
// whose output is the table of GZ13-REPORT.md.
//
//   gz13probe <device> <spv-dir>
//
// <device> is `drm:<render minor>` (VK_EXT_physical_device_drm) or
// `llvmpipe`. The shaders of <spv-dir> are built by run.sh. Output is
// `key = value` lines:
//
//   GH7   the compute limits, and limits*.spv: 1,024 threads on one axis
//         with 32,768 and with 65,536 bytes of work group memory
//   GH8   atomics-*.spv: the eleven atomic operations of GF24 on a device
//         address and on work group memory
//   GH9   layout-*.spv: local memory read and written in 8, 16 and 32 bits,
//         as work group memory with the explicit layout and as a slice of
//         a buffer
//   GH10  the storage image formats, and image-*.spv: a load and a store
//         without a format in the shader, compared byte by byte
//   GH11, GU9  prefix-*.spv: a prefix sum of 1,024 threads in the form of
//         GD13, against the sum on the CPU, with times
//
// Exit 0 when the probe ran, whatever it found. GZ13_GROUPS lists the work
// group counts of the prefix sum (1,64,1024). Only the Vulkan loader and
// libc.
#define _GNU_SOURCE
#include <errno.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <vulkan/vulkan.h>

static double now_ms(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec * 1e3 + t.tv_nsec / 1e6;
}

static void die(const char *what, long code) {
    fflush(stdout);
    fprintf(stderr, "gz13probe: %s: %ld\n", what, code);
    exit(2);
}

#define CHECK(call)                                                             \
    do {                                                                        \
        VkResult res_ = (call);                                                 \
        if (res_ != VK_SUCCESS) die(#call, res_);                               \
    } while (0)

struct gpu {
    VkInstance inst;
    VkPhysicalDevice phys;
    VkDevice dev;
    VkQueue queue;
    uint32_t family;
    VkPhysicalDeviceMemoryProperties mem;
    VkPhysicalDeviceLimits limits;
    int has_explicit, has_explicit8, has_explicit16, has_scalar, has_bda;
    int has_int8, has_int16, has_store8, has_store16, has_noformat_read, has_noformat_write;
    VkCommandPool pool;
    VkCommandBuffer cmd;
    VkFence fence;
    VkPipelineLayout layout;       // push constants only
    VkDescriptorSetLayout img_dsl; // two storage images
    VkPipelineLayout img_layout;
    VkDescriptorPool dpool;
    // One buffer for everything a shader reaches by address.
    VkBuffer buf;
    VkDeviceMemory buf_mem;
    VkDeviceAddress addr;
    uint8_t *map;
    VkDeviceSize size;
    const char *spv;
};

// The push constants of every kernel but image.comp.
struct push {
    uint64_t src, dst, aux;
    uint32_t count, mode;
};

static int has_ext(VkExtensionProperties *e, uint32_t n, const char *name) {
    for (uint32_t i = 0; i < n; i++)
        if (strcmp(e[i].extensionName, name) == 0) return 1;
    return 0;
}

static int pick(struct gpu *g, const char *want) {
    VkApplicationInfo app = {.sType = VK_STRUCTURE_TYPE_APPLICATION_INFO,
                             .pApplicationName = "gz13probe",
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

// The facts of the device, and the device with what the kernels need.
static void device(struct gpu *g) {
    VkPhysicalDevice p = g->phys;
    uint32_t ne = 0;
    vkEnumerateDeviceExtensionProperties(p, NULL, &ne, NULL);
    VkExtensionProperties *e = calloc(ne ? ne : 1, sizeof *e);
    vkEnumerateDeviceExtensionProperties(p, NULL, &ne, e);
    int ext_explicit = has_ext(e, ne, "VK_KHR_workgroup_memory_explicit_layout");
    int ext_zero = has_ext(e, ne, "VK_KHR_zero_initialize_workgroup_memory");

    VkPhysicalDeviceDriverProperties drv = {.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRIVER_PROPERTIES};
    VkPhysicalDeviceVulkan11Properties p11 = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_1_PROPERTIES, .pNext = &drv};
    VkPhysicalDeviceVulkan13Properties p13 = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_PROPERTIES, .pNext = &p11};
    VkPhysicalDeviceProperties2 p2 = {.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2,
                                      .pNext = &p13};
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
    printf("ext VK_KHR_workgroup_memory_explicit_layout = %s\n", ext_explicit ? "yes" : "no");
    printf("ext VK_KHR_zero_initialize_workgroup_memory = %s\n", ext_zero ? "yes" : "no");
    printf("limit maxComputeWorkGroupInvocations = %u\n", pr->limits.maxComputeWorkGroupInvocations);
    printf("limit maxComputeWorkGroupSize = %u %u %u\n", pr->limits.maxComputeWorkGroupSize[0],
           pr->limits.maxComputeWorkGroupSize[1], pr->limits.maxComputeWorkGroupSize[2]);
    printf("limit maxComputeWorkGroupCount = %u %u %u\n", pr->limits.maxComputeWorkGroupCount[0],
           pr->limits.maxComputeWorkGroupCount[1], pr->limits.maxComputeWorkGroupCount[2]);
    printf("limit maxComputeSharedMemorySize = %u\n", pr->limits.maxComputeSharedMemorySize);
    printf("limit maxPushConstantsSize = %u\n", pr->limits.maxPushConstantsSize);
    printf("subgroup size = %u (min %u, max %u)\n", p11.subgroupSize, p13.minSubgroupSize,
           p13.maxSubgroupSize);
    printf("subgroup maxComputeWorkgroupSubgroups = %u\n", p13.maxComputeWorkgroupSubgroups);
    printf("subgroup operations = 0x%x, stages = 0x%x\n", p11.subgroupSupportedOperations,
           p11.subgroupSupportedStages);

    VkPhysicalDeviceWorkgroupMemoryExplicitLayoutFeaturesKHR wf = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_WORKGROUP_MEMORY_EXPLICIT_LAYOUT_FEATURES_KHR};
    VkPhysicalDeviceVulkan13Features f13 = {.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES};
    VkPhysicalDeviceVulkan12Features f12 = {.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES,
                                            .pNext = &f13};
    VkPhysicalDeviceVulkan11Features f11 = {.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_1_FEATURES,
                                            .pNext = &f12};
    if (ext_explicit) f13.pNext = &wf;
    VkPhysicalDeviceFeatures2 f2 = {.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2, .pNext = &f11};
    vkGetPhysicalDeviceFeatures2(p, &f2);
    printf("feature workgroupMemoryExplicitLayout = %u\n", wf.workgroupMemoryExplicitLayout);
    printf("feature workgroupMemoryExplicitLayoutScalarBlockLayout = %u\n",
           wf.workgroupMemoryExplicitLayoutScalarBlockLayout);
    printf("feature workgroupMemoryExplicitLayout8BitAccess = %u\n", wf.workgroupMemoryExplicitLayout8BitAccess);
    printf("feature workgroupMemoryExplicitLayout16BitAccess = %u\n",
           wf.workgroupMemoryExplicitLayout16BitAccess);
    printf("feature shaderZeroInitializeWorkgroupMemory = %u\n", f13.shaderZeroInitializeWorkgroupMemory);
    printf("feature bufferDeviceAddress = %u\n", f12.bufferDeviceAddress);
    printf("feature scalarBlockLayout = %u\n", f12.scalarBlockLayout);
    printf("feature shaderInt8 = %u\n", f12.shaderInt8);
    printf("feature shaderInt16 = %u\n", f2.features.shaderInt16);
    printf("feature storageBuffer8BitAccess = %u\n", f12.storageBuffer8BitAccess);
    printf("feature storageBuffer16BitAccess = %u\n", f11.storageBuffer16BitAccess);
    printf("feature shaderStorageImageReadWithoutFormat = %u\n", f2.features.shaderStorageImageReadWithoutFormat);
    printf("feature shaderStorageImageWriteWithoutFormat = %u\n",
           f2.features.shaderStorageImageWriteWithoutFormat);
    printf("feature shaderStorageImageExtendedFormats = %u\n", f2.features.shaderStorageImageExtendedFormats);
    g->has_explicit = wf.workgroupMemoryExplicitLayout;
    g->has_explicit8 = wf.workgroupMemoryExplicitLayout8BitAccess;
    g->has_explicit16 = wf.workgroupMemoryExplicitLayout16BitAccess;
    g->has_scalar = f12.scalarBlockLayout;
    g->has_bda = f12.bufferDeviceAddress;
    g->has_int8 = f12.shaderInt8;
    g->has_int16 = f2.features.shaderInt16;
    g->has_store8 = f12.storageBuffer8BitAccess;
    g->has_store16 = f11.storageBuffer16BitAccess;
    g->has_noformat_read = f2.features.shaderStorageImageReadWithoutFormat;
    g->has_noformat_write = f2.features.shaderStorageImageWriteWithoutFormat;
    vkGetPhysicalDeviceMemoryProperties(p, &g->mem);
    free(e);
    if (!g->has_bda) die("no bufferDeviceAddress", 0);

    uint32_t nq = 0;
    vkGetPhysicalDeviceQueueFamilyProperties(p, &nq, NULL);
    VkQueueFamilyProperties *q = calloc(nq, sizeof *q);
    vkGetPhysicalDeviceQueueFamilyProperties(p, &nq, q);
    g->family = UINT32_MAX;
    for (uint32_t i = 0; i < nq && g->family == UINT32_MAX; i++)
        if (q[i].queueFlags & VK_QUEUE_COMPUTE_BIT) g->family = i;
    free(q);
    if (g->family == UINT32_MAX) die("no compute queue", 0);

    // Only the features that the kernels name.
    VkPhysicalDeviceWorkgroupMemoryExplicitLayoutFeaturesKHR ewf = wf;
    ewf.pNext = NULL;
    VkPhysicalDeviceVulkan12Features e12 = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES,
        .pNext = ext_explicit ? &ewf : NULL,
        .bufferDeviceAddress = VK_TRUE,
        .scalarBlockLayout = f12.scalarBlockLayout,
        .shaderInt8 = f12.shaderInt8,
        .storageBuffer8BitAccess = f12.storageBuffer8BitAccess};
    VkPhysicalDeviceVulkan11Features e11 = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_1_FEATURES,
        .pNext = &e12,
        .storageBuffer16BitAccess = f11.storageBuffer16BitAccess};
    VkPhysicalDeviceFeatures2 e2 = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2,
        .pNext = &e11,
        .features = {.shaderInt16 = f2.features.shaderInt16,
                     .shaderStorageImageReadWithoutFormat = f2.features.shaderStorageImageReadWithoutFormat,
                     .shaderStorageImageWriteWithoutFormat = f2.features.shaderStorageImageWriteWithoutFormat,
                     .shaderStorageImageExtendedFormats = f2.features.shaderStorageImageExtendedFormats}};
    const char *exts[1];
    uint32_t next = 0;
    if (ext_explicit) exts[next++] = "VK_KHR_workgroup_memory_explicit_layout";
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

    VkPushConstantRange range = {.stageFlags = VK_SHADER_STAGE_COMPUTE_BIT, .size = sizeof(struct push)};
    VkPipelineLayoutCreateInfo lci = {.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
                                      .pushConstantRangeCount = 1, .pPushConstantRanges = &range};
    CHECK(vkCreatePipelineLayout(g->dev, &lci, NULL, &g->layout));
    VkDescriptorSetLayoutBinding b[2] = {
        {.binding = 0, .descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE, .descriptorCount = 1,
         .stageFlags = VK_SHADER_STAGE_COMPUTE_BIT},
        {.binding = 1, .descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE, .descriptorCount = 1,
         .stageFlags = VK_SHADER_STAGE_COMPUTE_BIT}};
    VkDescriptorSetLayoutCreateInfo dsl = {.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
                                           .bindingCount = 2, .pBindings = b};
    CHECK(vkCreateDescriptorSetLayout(g->dev, &dsl, NULL, &g->img_dsl));
    VkPipelineLayoutCreateInfo ilci = {.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
                                       .setLayoutCount = 1, .pSetLayouts = &g->img_dsl};
    CHECK(vkCreatePipelineLayout(g->dev, &ilci, NULL, &g->img_layout));
    VkDescriptorPoolSize ps = {.type = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE, .descriptorCount = 2};
    VkDescriptorPoolCreateInfo dpci = {.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO,
                                       .maxSets = 1, .poolSizeCount = 1, .pPoolSizes = &ps};
    CHECK(vkCreateDescriptorPool(g->dev, &dpci, NULL, &g->dpool));
}

static uint32_t memory_type(struct gpu *g, uint32_t bits, VkMemoryPropertyFlags want) {
    for (uint32_t i = 0; i < g->mem.memoryTypeCount; i++)
        if ((bits & (1u << i)) && (g->mem.memoryTypes[i].propertyFlags & want) == want) return i;
    die("no memory type", want);
    return 0;
}

// The buffer that the kernels reach by address, mapped.
static void buffer(struct gpu *g, VkDeviceSize size) {
    VkBufferCreateInfo bci = {.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO, .size = size,
                              .usage = VK_BUFFER_USAGE_STORAGE_BUFFER_BIT |
                                       VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT |
                                       VK_BUFFER_USAGE_TRANSFER_SRC_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT};
    CHECK(vkCreateBuffer(g->dev, &bci, NULL, &g->buf));
    VkMemoryRequirements req;
    vkGetBufferMemoryRequirements(g->dev, g->buf, &req);
    VkMemoryAllocateFlagsInfo flags = {.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_FLAGS_INFO,
                                       .flags = VK_MEMORY_ALLOCATE_DEVICE_ADDRESS_BIT};
    VkMemoryAllocateInfo mai = {
        .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, .pNext = &flags, .allocationSize = req.size,
        .memoryTypeIndex = memory_type(g, req.memoryTypeBits,
                                       VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT |
                                           VK_MEMORY_PROPERTY_HOST_COHERENT_BIT)};
    CHECK(vkAllocateMemory(g->dev, &mai, NULL, &g->buf_mem));
    CHECK(vkBindBufferMemory(g->dev, g->buf, g->buf_mem, 0));
    void *map;
    CHECK(vkMapMemory(g->dev, g->buf_mem, 0, VK_WHOLE_SIZE, 0, &map));
    g->map = map;
    g->size = size;
    VkBufferDeviceAddressInfo ai = {.sType = VK_STRUCTURE_TYPE_BUFFER_DEVICE_ADDRESS_INFO, .buffer = g->buf};
    g->addr = vkGetBufferDeviceAddress(g->dev, &ai);
}

// A compute pipeline of <spv-dir>/<name>, or VK_NULL_HANDLE with the reason
// printed when the driver refuses the module or the pipeline.
static VkPipeline pipeline(struct gpu *g, const char *name, VkPipelineLayout layout) {
    char path[4096];
    snprintf(path, sizeof path, "%s/%s", g->spv, name);
    FILE *f = fopen(path, "rb");
    if (!f) {
        printf("%s = no such module\n", name);
        return VK_NULL_HANDLE;
    }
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
    if (res != VK_SUCCESS) {
        printf("%s = vkCreateShaderModule failed %d\n", name, res);
        return VK_NULL_HANDLE;
    }
    VkComputePipelineCreateInfo pci = {
        .sType = VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO,
        .stage = {.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
                  .stage = VK_SHADER_STAGE_COMPUTE_BIT, .module = m, .pName = "main"},
        .layout = layout};
    VkPipeline pipe = VK_NULL_HANDLE;
    double t0 = now_ms();
    res = vkCreateComputePipelines(g->dev, VK_NULL_HANDLE, 1, &pci, NULL, &pipe);
    vkDestroyShaderModule(g->dev, m, NULL);
    if (res != VK_SUCCESS) {
        printf("%s = vkCreateComputePipelines failed %d\n", name, res);
        return VK_NULL_HANDLE;
    }
    printf("%s pipeline_ms = %.1f\n", name, now_ms() - t0);
    return pipe;
}

static void submit(struct gpu *g) {
    CHECK(vkEndCommandBuffer(g->cmd));
    VkSubmitInfo si = {.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO, .commandBufferCount = 1,
                       .pCommandBuffers = &g->cmd};
    CHECK(vkQueueSubmit(g->queue, 1, &si, g->fence));
    CHECK(vkWaitForFences(g->dev, 1, &g->fence, VK_TRUE, UINT64_MAX));
    CHECK(vkResetFences(g->dev, 1, &g->fence));
}

static void begin(struct gpu *g) {
    VkCommandBufferBeginInfo bi = {.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
                                   .flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT};
    CHECK(vkBeginCommandBuffer(g->cmd, &bi));
}

// One dispatch of `groups` work groups on the x axis. Returns the time from
// the submit to the fence, in ms.
static double dispatch(struct gpu *g, VkPipeline pipe, const struct push *pc, uint32_t groups) {
    begin(g);
    vkCmdBindPipeline(g->cmd, VK_PIPELINE_BIND_POINT_COMPUTE, pipe);
    vkCmdPushConstants(g->cmd, g->layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof *pc, pc);
    vkCmdDispatch(g->cmd, groups, 1, 1);
    double t0 = now_ms();
    submit(g);
    return now_ms() - t0;
}

static uint32_t hash32(uint32_t x) {
    x ^= x >> 16;
    x *= 0x7feb352du;
    x ^= x >> 15;
    x *= 0x846ca68bu;
    return x ^ (x >> 16);
}

// The places of the buffer. Words unless said.
#define SRC_OFF 0ull                  // 4 MiB of input
#define DST_OFF (4ull << 20)          // 4 MiB of output
#define AUX_OFF (8ull << 20)          // 40 MiB: slices of local memory, slots
#define BUF_SIZE (48ull << 20)

// ------------------------------------------------------------------ GH7

// Whether `bytes` of work group memory are inside the device's limit.
static const char *inside(struct gpu *g, uint32_t bytes) {
    static char text[64];
    if (bytes <= g->limits.maxComputeSharedMemorySize) return "inside the limit";
    snprintf(text, sizeof text, "OVER the limit of %u", g->limits.maxComputeSharedMemorySize);
    return text;
}

static void gh7_one(struct gpu *g, const char *name, uint32_t bytes) {
    VkPipeline pipe = pipeline(g, name, g->layout);
    if (!pipe) return;
    uint32_t groups = 8;
    uint32_t *dst = (uint32_t *)(g->map + DST_OFF);
    memset(dst, 0xff, groups * 1024 * 4);
    struct push pc = {.src = g->addr + SRC_OFF, .dst = g->addr + DST_OFF, .aux = g->addr + AUX_OFF,
                      .count = groups * 1024};
    double ms = dispatch(g, pipe, &pc, groups);
    uint64_t bad = 0;
    for (uint32_t i = 0; i < groups * 1024; i++) bad += dst[i];
    printf("gh7 %s = %s (8 groups of 1024 threads, %u bytes shared, %s, wrong words %llu, %.2f ms)\n", name,
           bad == 0 ? "ok" : "WRONG", bytes, inside(g, bytes), (unsigned long long)bad, ms);
    vkDestroyPipeline(g->dev, pipe, NULL);
}

static void gh7(struct gpu *g) {
    gh7_one(g, "limits-32k.spv", 32768);
    gh7_one(g, "limits.spv", 65536);
}

// ------------------------------------------------------------------ GH8

static const char *ATOMIC[14] = {"add", "add_index", "sub", "umin", "umax", "smin", "smax",
                                 "and", "or", "xor", "exchange", "exchange_old", "compare_exchange",
                                 "compare_exchange_gave_up"};

// What the 16 words hold after `n` threads with the indices 0..n ran
// atomics.comp. Word 10 holds word 10 plus word 11.
static void atomics_expect(uint32_t n, uint32_t *w) {
    memset(w, 0, 16 * 4);
    w[0] = n;
    w[2] = 0x80000000u - 7u * n;
    w[3] = 0xffffffffu;
    w[7] = 0xffffffffu;
    int32_t lo = 0, hi = 0;
    uint32_t sum = 0x1234u;
    for (uint32_t i = 0; i < n; i++) {
        uint32_t h = hash32(i);
        w[1] += i;
        if ((h | 0x100u) < w[3]) w[3] = h | 0x100u;
        if ((h >> 1) > w[4]) w[4] = h >> 1;
        int32_t s = (int32_t)i - (int32_t)(n / 2) - 3;
        if (s < lo) lo = s;
        if (s > hi) hi = s;
        w[7] &= ~(1u << (h & 15u));
        w[8] |= 1u << (h & 15u);
        w[9] ^= h;
        sum += i + 1;
    }
    w[5] = (uint32_t)lo;
    w[6] = (uint32_t)hi;
    w[10] = sum;
    w[12] = n;
}

static void atomics_compare(const char *where, const uint32_t *got, uint32_t n, uint32_t sets) {
    uint32_t want[16];
    atomics_expect(n, want);
    for (int k = 0; k < 14; k++) {
        if (k == 11) continue;
        uint32_t wrong = 0, first = 0;
        for (uint32_t s = 0; s < sets; s++) {
            const uint32_t *w = got + s * 16;
            uint32_t have = k == 10 ? w[10] + w[11] : w[k];
            if (have != want[k]) {
                if (!wrong) first = have;
                wrong++;
            }
        }
        if (wrong)
            printf("gh8 %s %s = WRONG in %u of %u (got 0x%x, want 0x%x)\n", where, ATOMIC[k], wrong, sets,
                   first, want[k]);
        else
            printf("gh8 %s %s = ok (0x%x)\n", where, ATOMIC[k], want[k]);
    }
}

static void gh8(struct gpu *g) {
    uint32_t *dst = (uint32_t *)(g->map + DST_OFF);
    uint32_t *aux = (uint32_t *)(g->map + AUX_OFF);
    VkPipeline pipe = pipeline(g, "atomics-address.spv", g->layout);
    if (pipe) {
        uint32_t groups = 64, n = groups * 1024;
        memset(aux, 0, 16 * 4);
        aux[2] = 0x80000000u;
        aux[3] = 0xffffffffu;
        aux[7] = 0xffffffffu;
        aux[10] = 0x1234u;
        struct push pc = {.src = g->addr + SRC_OFF, .dst = g->addr + DST_OFF, .aux = g->addr + AUX_OFF,
                          .count = n};
        double ms = dispatch(g, pipe, &pc, groups);
        printf("gh8 address = %u threads on 16 words, %.2f ms\n", n, ms);
        atomics_compare("address", aux, n, 1);
        vkDestroyPipeline(g->dev, pipe, NULL);
    }
    pipe = pipeline(g, "atomics-workgroup.spv", g->layout);
    if (pipe) {
        uint32_t groups = 64;
        memset(dst, 0xee, groups * 16 * 4);
        struct push pc = {.src = g->addr + SRC_OFF, .dst = g->addr + DST_OFF, .aux = g->addr + AUX_OFF,
                          .count = groups * 1024};
        double ms = dispatch(g, pipe, &pc, groups);
        printf("gh8 workgroup = %u groups of 1024 threads on 16 words each, %.2f ms\n", groups, ms);
        atomics_compare("workgroup", dst, 1024, groups);
        vkDestroyPipeline(g->dev, pipe, NULL);
    }
}

// ------------------------------------------------------------------ GH9

static void gh9_one(struct gpu *g, const char *name, uint32_t groups, const char *note) {
    VkPipeline pipe = pipeline(g, name, g->layout);
    if (!pipe) return;
    uint32_t *dst = (uint32_t *)(g->map + DST_OFF);
    memset(dst, 0xff, groups * 1024 * 4);
    memset(g->map + AUX_OFF, 0xa5, (size_t)groups * 65536);
    struct push pc = {.src = g->addr + SRC_OFF, .dst = g->addr + DST_OFF, .aux = g->addr + AUX_OFF,
                      .count = groups * 1024};
    // Five runs. What follows the first line is of the last run.
    double ms = 0;
    uint32_t mask = 0, threads = 0, runs_wrong = 0;
    for (int r = 0; r < 5; r++) {
        memset(dst, 0xff, groups * 1024 * 4);
        memset(g->map + AUX_OFF, 0xa5, (size_t)groups * 65536);
        ms = dispatch(g, pipe, &pc, groups);
        uint32_t here = 0;
        for (uint32_t i = 0; i < groups * 1024; i++) {
            mask |= dst[i] & 0x1f;
            here += (dst[i] & 0x1f) != 0;
        }
        threads += here;
        runs_wrong += here != 0;
    }
    printf("gh9 %s = %s (5 runs of %u groups, %s, wrong steps 0x%x in %u threads of %u runs, last run %.2f "
           "ms)\n", name, mask == 0 ? "ok" : "WRONG", groups, note, mask, threads, runs_wrong, ms);
    if (mask & 4) {
        // What the threads of step 4 saw in place of the 16-bit value: the
        // bytes that step 1 left there (the store of the other thread had
        // not arrived at the barrier), or another value.
        uint32_t old_bytes = 0, half = 0, other = 0;
        for (uint32_t i = 0; i < groups * 1024; i++) {
            if (!(dst[i] & 4)) continue;
            uint32_t grp = i / 1024, seen = dst[8192 + i] & 0xffffu, j = dst[8192 + i] >> 16;
            uint32_t want = (((j * 0x85ebca6bu) >> 11) ^ (grp * 131u)) & 0xffffu;
            uint32_t b0 = (((j * 2) * 0x9e3779b9u) >> 13 ^ grp * 29u) & 0xffu;
            uint32_t b1 = (((j * 2 + 1) * 0x9e3779b9u) >> 13 ^ grp * 29u) & 0xffu;
            uint32_t was = b0 | b1 << 8;
            if (seen == was)
                old_bytes++;
            else if ((seen & 0xffu) == (want & 0xffu) || (seen >> 8) == (want >> 8))
                half++;
            else
                other++;
            if (old_bytes + half + other == 1)
                printf("gh9 %s first wrong read = group %u thread %u, 16-bit index %u: saw 0x%04x, want "
                       "0x%04x, step 1 left 0x%04x\n", name, grp, i % 1024, j, seen, want, was);
        }
        printf("gh9 %s wrong reads = %u saw the bytes of step 1, %u saw one right byte, %u another value\n",
               name, old_bytes, half, other);
    }
    if (strstr(name, "address")) {
        // What the kernel left in the buffer, read by the CPU: every 16-bit
        // value of step 4 but those of the word of step 16. A wrong value
        // that is still the bytes of step 1 is a store that was lost.
        const uint16_t *h = (const uint16_t *)(g->map + AUX_OFF);
        uint32_t wrong = 0, lost = 0, groups_wrong = 0;
        for (uint32_t grp = 0; grp < groups; grp++) {
            uint32_t here = 0;
            for (uint32_t j = 0; j < 32768; j++) {
                if (j == 10 || j == 11) continue;
                uint32_t want = (((j * 0x85ebca6bu) >> 11) ^ (grp * 131u)) & 0xffffu;
                uint32_t got = h[grp * 32768 + j];
                if (got == want) continue;
                uint32_t b0 = (((j * 2) * 0x9e3779b9u) >> 13 ^ grp * 29u) & 0xffu;
                uint32_t b1 = (((j * 2 + 1) * 0x9e3779b9u) >> 13 ^ grp * 29u) & 0xffu;
                lost += got == (b0 | b1 << 8);
                if (!wrong)
                    printf("gh9 %s first wrong = group %u, 16-bit index %u: got 0x%04x, want 0x%04x, "
                           "step 1 left 0x%04x\n", name, grp, j, got, want, b0 | b1 << 8);
                wrong++;
                here++;
            }
            groups_wrong += here != 0;
        }
        printf("gh9 %s memory = %u of %u 16-bit values wrong in %u of %u groups, %u of them a lost store\n",
               name, wrong, groups * 32766, groups_wrong, groups, lost);
    }
    vkDestroyPipeline(g->dev, pipe, NULL);
}

static void gh9(struct gpu *g) {
    if (g->has_explicit && g->has_explicit8 && g->has_explicit16 && g->has_int8 && g->has_int16)
    {
        char note[64];
        snprintf(note, sizeof note, "%s", inside(g, 32768));
        gh9_one(g, "layout-workgroup-32k.spv", 8, note);
        snprintf(note, sizeof note, "%s", inside(g, 65536));
        gh9_one(g, "layout-workgroup.spv", 8, note);
    } else
        printf("gh9 layout-workgroup.spv = not run: the device lacks the feature\n");
    if (g->has_store8 && g->has_store16 && g->has_scalar && g->has_int8 && g->has_int16)
    {
        gh9_one(g, "layout-address.spv", 8, "65536 bytes of a buffer for each group");
        gh9_one(g, "layout-address-coherent.spv", 8, "65536 bytes of a buffer for each group");
    }
    else
        printf("gh9 layout-address.spv = not run: the device lacks 8-bit or 16-bit storage\n");
}

// A store by address, a barrier, a load by another thread: order-*.spv.
// `first` is 0, or the width of the cells that the same bytes held before.
static void order_one(struct gpu *g, int width, int bar, int first, int coherent) {
    static const char *bars[3] = {"barrier", "memoryBarrierBuffer and barrier", "memoryBarrier and barrier"};
    enum { RUNS = 5 };
    uint32_t groups = 8;
    uint32_t *dst = (uint32_t *)(g->map + DST_OFF);
    char name[64], what[96];
    if (first) {
        snprintf(name, sizeof name, "order-%d-%d-after%d%s.spv", width, bar, first, coherent ? "-coherent" : "");
        snprintf(what, sizeof what, "order %d bits after %d bits, %s, %s", width, first,
                 coherent ? "coherent" : "not coherent", bars[bar]);
    } else {
        snprintf(name, sizeof name, "order-%d-%d.spv", width, bar);
        snprintf(what, sizeof what, "order %d bits, %s", width, bars[bar]);
    }
    VkPipeline pipe = pipeline(g, name, g->layout);
    if (!pipe) return;
    uint64_t loads = 0, threads = 0, left = 0, loads1 = 0;
    uint32_t runs_wrong = 0;
    for (int r = 0; r < RUNS; r++) {
        memset(dst, 0xff, groups * 1024 * 4);
        memset(g->map + AUX_OFF, 0, (size_t)groups * 65536 * (width / 8));
        struct push pc = {.src = g->addr + SRC_OFF, .dst = g->addr + DST_OFF, .aux = g->addr + AUX_OFF,
                          .count = groups * 1024};
        dispatch(g, pipe, &pc, groups);
        uint64_t before = loads;
        for (uint32_t i = 0; i < groups * 1024; i++) {
            loads += dst[i] & 0xffffu;
            loads1 += dst[i] >> 16;
            threads += (dst[i] & 0xffffu) != 0;
        }
        runs_wrong += loads != before;
        // What the CPU finds in the buffer afterwards.
        for (uint32_t grp = 0; grp < groups; grp++) {
            for (uint32_t j = 0; j < 65536; j++) {
                uint32_t want = ((((j * 0x9e3779b9u) >> 9) ^ (grp * 77u)) | 1u) & (uint32_t)((1ull << width) - 1);
                size_t at = AUX_OFF + ((size_t)grp * 65536 + j) * (width / 8);
                uint32_t got = width == 8 ? g->map[at]
                               : width == 16 ? *(uint16_t *)(g->map + at) : *(uint32_t *)(g->map + at);
                left += got != want;
            }
        }
    }
    printf("%s = %s (%d runs of %u threads and %u loads: %llu loads in %llu threads of %u runs did not see "
           "the store, %llu wrong loads in the round before, %llu cells wrong afterwards)\n",
           what, loads == 0 && left == 0 && loads1 == 0 ? "ok" : "WRONG", RUNS, groups * 1024,
           groups * 1024 * 64, (unsigned long long)loads, (unsigned long long)threads, runs_wrong,
           (unsigned long long)loads1, (unsigned long long)left);
    vkDestroyPipeline(g->dev, pipe, NULL);
}

static void order(struct gpu *g) {
    if (!(g->has_store8 && g->has_store16 && g->has_scalar && g->has_int8 && g->has_int16)) {
        printf("order = not run: the device lacks 8-bit or 16-bit storage\n");
        return;
    }
    for (int width = 8; width <= 32; width *= 2) {
        for (int bar = 0; bar < 3; bar++) order_one(g, width, bar, 0, 0);
        for (int first = 8; first <= 32; first *= 2) {
            order_one(g, width, 1, first, 0);
            order_one(g, width, 1, first, 1);
        }
    }
}

// ----------------------------------------------------------- GH11, GU9

static int by_double(const void *a, const void *b) {
    double x = *(const double *)a, y = *(const double *)b;
    return (x > y) - (x < y);
}

// One kernel at one grid: `runs` dispatches, each checked against `want`.
static void prefix_run(struct gpu *g, const char *name, VkPipeline pipe, uint32_t groups, uint32_t count,
                       const uint32_t *want, int check) {
    enum { RUNS = 5 };
    uint32_t *dst = (uint32_t *)(g->map + DST_OFF);
    struct push pc = {.src = g->addr + SRC_OFF, .dst = g->addr + DST_OFF, .aux = g->addr + AUX_OFF,
                      .count = count};
    double ms[RUNS];
    uint64_t wrong = 0;
    for (int r = 0; r < RUNS; r++) {
        memset(dst, 0x5a, (size_t)groups * 1024 * 4);
        ms[r] = dispatch(g, pipe, &pc, groups);
        if (!check) continue;
        for (uint32_t i = 0; i < count; i++) wrong += dst[i] != want[i];
        // A thread past the global size stores nothing.
        for (uint32_t i = count; i < groups * 1024; i++) wrong += dst[i] != 0x5a5a5a5au;
    }
    qsort(ms, RUNS, sizeof *ms, by_double);
    printf("gu9 %s groups %u threads %u = %s, ms min %.3f median %.3f max %.3f, per group median %.4f\n",
           name, groups, count, !check ? "timed" : wrong == 0 ? "ok" : "WRONG", ms[0], ms[RUNS / 2],
           ms[RUNS - 1], ms[RUNS / 2] / groups);
    if (wrong) printf("gu9 %s groups %u wrong words = %llu\n", name, groups, (unsigned long long)wrong);
}

static void gu9(struct gpu *g) {
    // The address forms are coherent, but the one named plain.
    static const char *names[] = {"prefix-workgroup-alternate.spv", "prefix-workgroup-single.spv",
                                  "prefix-address-alternate.spv", "prefix-address-single.spv",
                                  "prefix-address-plain.spv"};
    uint32_t list[8], nlist = 0;
    const char *env = getenv("GZ13_GROUPS");
    char *copy = strdup(env && *env ? env : "1,64,1024");
    for (char *tok = strtok(copy, ","); tok && nlist < 8; tok = strtok(NULL, ",")) {
        uint32_t v = (uint32_t)strtoul(tok, NULL, 10);
        if (v >= 1 && v <= 1024) list[nlist++] = v;
    }
    free(copy);
    uint32_t *src = (uint32_t *)(g->map + SRC_OFF);
    uint32_t *want = malloc(1024 * 1024 * 4);
    for (uint32_t i = 0; i < 1024 * 1024; i++) src[i] = hash32(i ^ 0x1780u);

    VkPipeline plain = pipeline(g, "plain.spv", g->layout);
    for (uint32_t li = 0; li < nlist; li++) {
        uint32_t groups = list[li];
        // The CPU's sum: it starts again in each work group.
        double t0 = now_ms();
        for (uint32_t grp = 0; grp < groups; grp++) {
            uint32_t sum = 0;
            for (uint32_t t = 0; t < 1024; t++) {
                sum += src[grp * 1024 + t];
                want[grp * 1024 + t] = sum;
            }
        }
        printf("gu9 cpu groups %u = %.4f ms\n", groups, now_ms() - t0);
        if (plain) prefix_run(g, "plain.spv", plain, groups, groups * 1024, want, 0);
    }
    for (size_t k = 0; k < sizeof names / sizeof *names; k++) {
        int wg = strstr(names[k], "workgroup") != NULL;
        if (wg && !g->has_explicit) {
            printf("gu9 %s = not run: the device lacks the explicit layout\n", names[k]);
            continue;
        }
        VkPipeline pipe = pipeline(g, names[k], g->layout);
        if (!pipe) continue;
        for (uint32_t li = 0; li < nlist; li++) {
            uint32_t groups = list[li];
            for (uint32_t grp = 0; grp < groups; grp++) {
                uint32_t sum = 0;
                for (uint32_t t = 0; t < 1024; t++) {
                    sum += src[grp * 1024 + t];
                    want[grp * 1024 + t] = sum;
                }
            }
            prefix_run(g, names[k], pipe, groups, groups * 1024, want, 1);
            // The last group is cut at 524 threads: the guard of GF21.
            prefix_run(g, names[k], pipe, groups, groups * 1024 - 500, want, 1);
        }
        vkDestroyPipeline(g->dev, pipe, NULL);
    }
    if (plain) vkDestroyPipeline(g->dev, plain, NULL);
    free(want);
}

// ----------------------------------------------------------------- GH10

// kind: 0 float (image2D), 1 signed (iimage2D), 2 unsigned (uimage2D),
// 3 depth or stencil: the properties only.
static const struct {
    VkFormat f;
    const char *name;
    int kind, bytes;
} FORMATS[] = {
#define F(n, k, b) {VK_FORMAT_##n, #n, k, b}
    F(R8_UNORM, 0, 1), F(R8_SNORM, 0, 1), F(R8_UINT, 2, 1), F(R8_SINT, 1, 1),
    F(R8G8_UNORM, 0, 2), F(R8G8_SNORM, 0, 2), F(R8G8_UINT, 2, 2), F(R8G8_SINT, 1, 2),
    F(R8G8B8_UNORM, 0, 3),
    F(R8G8B8A8_UNORM, 0, 4), F(R8G8B8A8_SNORM, 0, 4), F(R8G8B8A8_UINT, 2, 4), F(R8G8B8A8_SINT, 1, 4),
    F(R8G8B8A8_SRGB, 0, 4), F(B8G8R8A8_UNORM, 0, 4), F(B8G8R8A8_SRGB, 0, 4),
    F(A8B8G8R8_UNORM_PACK32, 0, 4),
    F(R16_UNORM, 0, 2), F(R16_SNORM, 0, 2), F(R16_UINT, 2, 2), F(R16_SINT, 1, 2), F(R16_SFLOAT, 0, 2),
    F(R16G16_UNORM, 0, 4), F(R16G16_SNORM, 0, 4), F(R16G16_UINT, 2, 4), F(R16G16_SINT, 1, 4),
    F(R16G16_SFLOAT, 0, 4),
    F(R16G16B16A16_UNORM, 0, 8), F(R16G16B16A16_SNORM, 0, 8), F(R16G16B16A16_UINT, 2, 8),
    F(R16G16B16A16_SINT, 1, 8), F(R16G16B16A16_SFLOAT, 0, 8),
    F(R32_UINT, 2, 4), F(R32_SINT, 1, 4), F(R32_SFLOAT, 0, 4),
    F(R32G32_UINT, 2, 8), F(R32G32_SINT, 1, 8), F(R32G32_SFLOAT, 0, 8),
    F(R32G32B32A32_UINT, 2, 16), F(R32G32B32A32_SINT, 1, 16), F(R32G32B32A32_SFLOAT, 0, 16),
    F(A2B10G10R10_UNORM_PACK32, 0, 4), F(A2B10G10R10_UINT_PACK32, 2, 4),
    F(A2R10G10B10_UNORM_PACK32, 0, 4), F(B10G11R11_UFLOAT_PACK32, 0, 4),
    F(E5B9G9R9_UFLOAT_PACK32, 0, 4),
    F(R5G6B5_UNORM_PACK16, 0, 2), F(B5G6R5_UNORM_PACK16, 0, 2), F(A1R5G5B5_UNORM_PACK16, 0, 2),
    F(R5G5B5A1_UNORM_PACK16, 0, 2), F(R4G4B4A4_UNORM_PACK16, 0, 2), F(B4G4R4A4_UNORM_PACK16, 0, 2),
    F(D16_UNORM, 3, 2), F(D32_SFLOAT, 3, 4), F(D24_UNORM_S8_UINT, 3, 4), F(D32_SFLOAT_S8_UINT, 3, 8),
    F(S8_UINT, 3, 1),
#undef F
};

#define IMG_W 16
#define IMG_H 16

struct image {
    VkImage img;
    VkDeviceMemory mem;
    VkImageView view;
};

static int image_make(struct gpu *g, VkFormat f, struct image *im) {
    VkImageCreateInfo ici = {.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO, .imageType = VK_IMAGE_TYPE_2D,
                             .format = f, .extent = {IMG_W, IMG_H, 1}, .mipLevels = 1, .arrayLayers = 1,
                             .samples = VK_SAMPLE_COUNT_1_BIT, .tiling = VK_IMAGE_TILING_OPTIMAL,
                             .usage = VK_IMAGE_USAGE_STORAGE_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT |
                                      VK_IMAGE_USAGE_TRANSFER_DST_BIT};
    if (vkCreateImage(g->dev, &ici, NULL, &im->img) != VK_SUCCESS) return -1;
    VkMemoryRequirements req;
    vkGetImageMemoryRequirements(g->dev, im->img, &req);
    VkMemoryAllocateInfo mai = {.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
                                .allocationSize = req.size,
                                .memoryTypeIndex = memory_type(g, req.memoryTypeBits, 0)};
    CHECK(vkAllocateMemory(g->dev, &mai, NULL, &im->mem));
    CHECK(vkBindImageMemory(g->dev, im->img, im->mem, 0));
    VkImageViewCreateInfo vci = {.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO, .image = im->img,
                                 .viewType = VK_IMAGE_VIEW_TYPE_2D, .format = f,
                                 .subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1}};
    CHECK(vkCreateImageView(g->dev, &vci, NULL, &im->view));
    return 0;
}

static void image_free(struct gpu *g, struct image *im) {
    vkDestroyImageView(g->dev, im->view, NULL);
    vkDestroyImage(g->dev, im->img, NULL);
    vkFreeMemory(g->dev, im->mem, NULL);
}

static void to_general(struct gpu *g, VkImage img) {
    VkImageMemoryBarrier b = {.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
                              .dstAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT | VK_ACCESS_SHADER_READ_BIT |
                                               VK_ACCESS_SHADER_WRITE_BIT,
                              .oldLayout = VK_IMAGE_LAYOUT_UNDEFINED, .newLayout = VK_IMAGE_LAYOUT_GENERAL,
                              .srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
                              .dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED, .image = img,
                              .subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1}};
    vkCmdPipelineBarrier(g->cmd, VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT,
                         VK_PIPELINE_STAGE_TRANSFER_BIT | VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, 0, 0, NULL,
                         0, NULL, 1, &b);
}

static void all_barrier(struct gpu *g) {
    VkMemoryBarrier b = {.sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER,
                         .srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT | VK_ACCESS_SHADER_WRITE_BIT,
                         .dstAccessMask = VK_ACCESS_TRANSFER_READ_BIT | VK_ACCESS_SHADER_READ_BIT |
                                          VK_ACCESS_SHADER_WRITE_BIT};
    vkCmdPipelineBarrier(g->cmd, VK_PIPELINE_STAGE_TRANSFER_BIT | VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
                         VK_PIPELINE_STAGE_TRANSFER_BIT | VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, 0, 1, &b, 0,
                         NULL, 0, NULL);
}

static void gh10(struct gpu *g) {
    static const char *spv[3] = {"image-float.spv", "image-int.spv", "image-uint.spv"};
    VkPipeline pipes[3] = {VK_NULL_HANDLE, VK_NULL_HANDLE, VK_NULL_HANDLE};
    int noformat = g->has_noformat_read && g->has_noformat_write;
    if (noformat)
        for (int k = 0; k < 3; k++) pipes[k] = pipeline(g, spv[k], g->img_layout);
    VkDescriptorSetAllocateInfo dai = {.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
                                       .descriptorPool = g->dpool, .descriptorSetCount = 1,
                                       .pSetLayouts = &g->img_dsl};
    VkDescriptorSet set;
    CHECK(vkAllocateDescriptorSets(g->dev, &dai, &set));
    uint8_t *in = g->map + SRC_OFF, *out = g->map + DST_OFF;
    unsigned storage = 0, same = 0, total = sizeof FORMATS / sizeof *FORMATS;
    for (size_t i = 0; i < total; i++) {
        VkFormat f = FORMATS[i].f;
        VkFormatProperties3 p3 = {.sType = VK_STRUCTURE_TYPE_FORMAT_PROPERTIES_3};
        VkFormatProperties2 p2 = {.sType = VK_STRUCTURE_TYPE_FORMAT_PROPERTIES_2, .pNext = &p3};
        vkGetPhysicalDeviceFormatProperties2(g->phys, f, &p2);
        VkFormatFeatureFlags2 o = p3.optimalTilingFeatures;
        int st = !!(o & VK_FORMAT_FEATURE_2_STORAGE_IMAGE_BIT);
        int rd = !!(o & VK_FORMAT_FEATURE_2_STORAGE_READ_WITHOUT_FORMAT_BIT);
        int wr = !!(o & VK_FORMAT_FEATURE_2_STORAGE_WRITE_WITHOUT_FORMAT_BIT);
        int at = !!(o & VK_FORMAT_FEATURE_2_STORAGE_IMAGE_ATOMIC_BIT);
        int sm = !!(o & VK_FORMAT_FEATURE_2_SAMPLED_IMAGE_BIT);
        storage += st;
        char result[2][128] = {"not run", "not run"};
        int kind = FORMATS[i].kind;
        struct image a, b;
        int run = st && rd && wr && kind < 3 && pipes[kind];
        if (run && image_make(g, f, &a) != 0) {
            snprintf(result[0], sizeof result[0], "no image");
            run = 0;
        }
        if (run && image_make(g, f, &b) != 0) {
            image_free(g, &a);
            snprintf(result[0], sizeof result[0], "no image");
            run = 0;
        }
        // Two patterns. Bytes 0x52 to 0x57: every number of every float
        // format of the list is normal. The second, bytes 0x30 to 0x3f:
        // no NaN and no infinity, B10G11R11 holds numbers with the exponent
        // 0, and E5B9G9R9 holds numbers that have a second encoding.
        for (int pat = 0; run && pat < 2; pat++) {
            size_t bytes = (size_t)IMG_W * IMG_H * FORMATS[i].bytes;
            for (size_t k = 0; k < bytes; k++)
                in[k] = pat == 0 ? 0x52 + (uint8_t)((k * 5 + k / 7) % 6) : 0x30 + (uint8_t)((k * 7 + k / 5) & 15);
            memset(out, 0, bytes);
            VkDescriptorImageInfo ia = {.imageView = a.view, .imageLayout = VK_IMAGE_LAYOUT_GENERAL};
            VkDescriptorImageInfo ib = {.imageView = b.view, .imageLayout = VK_IMAGE_LAYOUT_GENERAL};
            VkWriteDescriptorSet w[2] = {
                {.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, .dstSet = set, .dstBinding = 0,
                 .descriptorCount = 1, .descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE, .pImageInfo = &ia},
                {.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, .dstSet = set, .dstBinding = 1,
                 .descriptorCount = 1, .descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE, .pImageInfo = &ib}};
            vkUpdateDescriptorSets(g->dev, 2, w, 0, NULL);
            VkBufferImageCopy up = {.bufferOffset = SRC_OFF,
                                    .imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1},
                                    .imageExtent = {IMG_W, IMG_H, 1}};
            VkBufferImageCopy down = up;
            down.bufferOffset = DST_OFF;
            begin(g);
            if (pat == 0) {
                to_general(g, a.img);
                to_general(g, b.img);
            }
            vkCmdCopyBufferToImage(g->cmd, g->buf, a.img, VK_IMAGE_LAYOUT_GENERAL, 1, &up);
            all_barrier(g);
            vkCmdBindPipeline(g->cmd, VK_PIPELINE_BIND_POINT_COMPUTE, pipes[kind]);
            vkCmdBindDescriptorSets(g->cmd, VK_PIPELINE_BIND_POINT_COMPUTE, g->img_layout, 0, 1, &set, 0, NULL);
            vkCmdDispatch(g->cmd, IMG_W / 8, IMG_H / 8, 1);
            all_barrier(g);
            vkCmdCopyImageToBuffer(g->cmd, b.img, VK_IMAGE_LAYOUT_GENERAL, g->buf, 1, &down);
            submit(g);
            size_t diff = 0;
            int far = 0;
            for (size_t k = 0; k < bytes; k++) {
                int d = abs((int)in[k] - (int)out[k]);
                diff += d != 0;
                if (d > far) far = d;
            }
            if (diff == 0) {
                snprintf(result[pat], sizeof result[pat], "same bytes");
                same += pat == 0;
            } else {
                snprintf(result[pat], sizeof result[pat], "DIFFERENT in %zu of %zu bytes, by at most %d", diff,
                         bytes, far);
            }
        }
        if (run) {
            image_free(g, &a);
            image_free(g, &b);
        }
        printf("gh10 %s = sampled %d, storage %d, read without format %d, write without format %d, "
               "atomic %d, load and store: %s, second pattern: %s\n",
               FORMATS[i].name, sm, st, rd, wr, at, result[0], result[1]);
    }
    printf("gh10 total = %u formats, %u storage, %u with the same bytes after a load and a store\n", total,
           storage, same);
    for (int k = 0; k < 3; k++)
        if (pipes[k]) vkDestroyPipeline(g->dev, pipes[k], NULL);
}

int main(int argc, char **argv) {
    setvbuf(stdout, NULL, _IOLBF, 0);
    if (argc != 3) {
        fprintf(stderr, "usage: gz13probe <drm:N|llvmpipe> <spv-dir>\n");
        return 2;
    }
    struct gpu g = {0};
    g.spv = argv[2];
    if (pick(&g, argv[1]) != 0) {
        printf("device = none that matches %s\n", argv[1]);
        return 0;
    }
    device(&g);
    buffer(&g, BUF_SIZE);
    gh7(&g);
    gh8(&g);
    gh9(&g);
    order(&g);
    gh10(&g);
    gu9(&g);
    CHECK(vkDeviceWaitIdle(g.dev));
    printf("done = yes\n");
    return 0;
}
