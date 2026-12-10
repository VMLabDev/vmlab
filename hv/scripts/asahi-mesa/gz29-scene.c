/*
 * The Vulkan program of asahi GZ29 (hv/docs/plans/phase-asahi/GS1-GPU.md,
 * row GZ29): the known picture through Vulkan, the proof of GS3. It renders
 * one fixed scene of 256 by 192 pixels with Vulkan 1.3 into an RGBA8 image
 * in optimal tiling with a 16-bit depth buffer. Each frame is one command
 * buffer:
 *
 * 1. a compute shader fills an RGBA8 image of 32 by 24 texels by
 *    imageStore (gz29-scene.comp), and a barrier makes it a texture for
 *    the fragment shader;
 * 2. a render pass of dynamic rendering clears the colour to a dark blue
 *    and the depth to 1.0, and draws:
 *    a. a quad on the left at depth 0.5 that samples that image, nearest,
 *       four pixels a texel;
 *    b. inside a precise occlusion query, a yellow quad at depth 0.75 that
 *       the textured quad hides in part, so that exactly 5,120 of its
 *       6,144 samples pass the depth test (its edges are on pixel
 *       boundaries, so any conforming rasteriser counts the same);
 *    c. a cyan quad at half alpha at depth 0.25, blended over both quads
 *       and the clear colour, its depth not written;
 * 3. vkCmdCopyQueryPoolResults writes the count into a uniform buffer;
 * 4. a second render pass loads the colour and the depth and draws the
 *    indicator below the quads, whose colours the count decides
 *    (gz29-scene.frag): green when it is 5,120 and red when it is not,
 *    and the count's 16 bits;
 * 5. the image is copied into a buffer that the CPU reads.
 *
 * In the guest (no argument) it takes the one physical device, which must
 * be Mesa's Vulkan driver for the AGX (honeykrisp), renders five frames,
 * each timed from the submit to the fence (GU3), checks that every frame
 * reads back the same as the first and that vkGetQueryPoolResults reads
 * 5,120 after each, and copies the last into the middle of the framebuffer
 * device /dev/fb0, the `simple-framebuffer` of the boot framebuffer
 * (N23). The screenshot of the native frame protocol then shows it.
 *
 * With `--reference <file>` it renders the same frames on whatever device
 * the loader gives, needs no framebuffer device, and writes the picture to
 * the file as a binary PPM, top row first: the reference picture, rendered
 * on the host's Vulkan (hv/scripts/asahi-gz29-reference.sh: lavapipe in a
 * container), and the picture of the manual check on the pinned Fedora
 * image, where the driver is Fedora's.
 *
 * The picture is chosen so that a conforming device gives the same pixels
 * away from the edges (GX5): rectangles on pixel boundaries, a texture
 * sampled nearest at whole texels, and alpha of a half. Written for this
 * repo (C1, D3); it copies nothing of Mesa.
 */
#include <fcntl.h>
#include <linux/fb.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>
#include <vulkan/vulkan.h>

#include "gz29-scene.comp.h"
#include "gz29-scene.frag.h"
#include "gz29-scene.vert.h"

#define NAME "gz29-scene"
#define WIDTH 256
#define HEIGHT 192
#define FILL_W 32
#define FILL_H 24
#define FRAMES 5
/* VK_DRIVER_ID_MESA_HONEYKRISP, by its value, for Vulkan headers older
 * than the enumerant (the reference's container). */
#define DRIVER_ID_HONEYKRISP ((VkDriverId)26)
/* The samples of the yellow quad that pass the depth test: 96 by 64, less
 * the 32 by 32 behind the textured quad. */
#define EXPECT 5120u

/* The push constants of both graphics stages (gz29-scene.vert). */
struct draw {
	float rect[4];
	float colour[4];
	float depth;
	int32_t mode;
	uint32_t expect;
	uint32_t pad;
};

static const float unit_square[12] = {
	0.0f, 0.0f, 1.0f, 0.0f, 0.0f, 1.0f, 0.0f, 1.0f, 1.0f, 0.0f, 1.0f, 1.0f,
};

static const struct draw textured_quad = {
	.rect = { 16, 16, 144, 112 }, .depth = 0.5f, .mode = 1,
};
static const struct draw probe_quad = {
	.rect = { 112, 80, 208, 144 }, .colour = { 1.0f, 0.75f, 0.0f, 1.0f }, .depth = 0.75f,
};
static const struct draw blended_quad = {
	.rect = { 96, 48, 176, 128 }, .colour = { 0.0f, 1.0f, 1.0f, 0.5f }, .depth = 0.25f,
};
static const struct draw indicator = {
	.rect = { 32, 152, 224, 176 }, .depth = 0.0f, .mode = 2, .expect = EXPECT,
};

static int fail(const char *what)
{
	printf(NAME ": %s failed\n", what);
	return 1;
}

static int check(VkResult r, const char *what)
{
	if (r != VK_SUCCESS) {
		printf(NAME ": %s failed (VkResult %d)\n", what, (int)r);
		return 1;
	}
	return 0;
}

#define TRY(call, what)                 \
	do {                            \
		if (check((call), what)) \
			return 1;       \
	} while (0)

static uint64_t now_us(void)
{
	struct timespec t;
	clock_gettime(CLOCK_MONOTONIC, &t);
	return (uint64_t)t.tv_sec * 1000000u + (uint64_t)t.tv_nsec / 1000u;
}

/* Everything the frames use. */
struct scene {
	VkPhysicalDevice physical;
	VkPhysicalDeviceMemoryProperties memory;
	VkDevice device;
	VkQueue queue;
	uint32_t qf;
	VkImage fill, colour, depth;
	VkImageView fill_view, colour_view, depth_view;
	VkDeviceMemory fill_mem, colour_mem, depth_mem;
	VkBuffer vbo, ubo, readback;
	VkDeviceMemory vbo_mem, ubo_mem, readback_mem;
	void *pixels;
	VkSampler sampler;
	VkDescriptorSetLayout set_layout;
	VkDescriptorPool pool;
	VkDescriptorSet set;
	VkPipelineLayout layout;
	VkPipeline compute, opaque, blend;
	VkQueryPool queries;
	VkCommandPool commands;
	VkCommandBuffer cb;
	VkFence fence;
};

static int memory_type(const struct scene *s, uint32_t bits, VkMemoryPropertyFlags want)
{
	for (uint32_t i = 0; i < s->memory.memoryTypeCount; i++)
		if ((bits & (1u << i)) && (s->memory.memoryTypes[i].propertyFlags & want) == want)
			return (int)i;
	return -1;
}

static int bind_memory(struct scene *s, VkMemoryRequirements req, VkMemoryPropertyFlags want,
		       VkDeviceMemory *out)
{
	int type = memory_type(s, req.memoryTypeBits, want);
	if (type < 0)
		return fail("a memory type");
	VkMemoryAllocateInfo info = {
		.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
		.allocationSize = req.size,
		.memoryTypeIndex = (uint32_t)type,
	};
	TRY(vkAllocateMemory(s->device, &info, NULL, out), "vkAllocateMemory");
	return 0;
}

static int image(struct scene *s, VkFormat format, uint32_t w, uint32_t h, VkImageUsageFlags usage,
		 VkImageAspectFlags aspect, VkImage *out, VkDeviceMemory *mem, VkImageView *view)
{
	VkImageCreateInfo info = {
		.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
		.imageType = VK_IMAGE_TYPE_2D,
		.format = format,
		.extent = { w, h, 1 },
		.mipLevels = 1,
		.arrayLayers = 1,
		.samples = VK_SAMPLE_COUNT_1_BIT,
		.tiling = VK_IMAGE_TILING_OPTIMAL,
		.usage = usage,
		.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED,
	};
	TRY(vkCreateImage(s->device, &info, NULL, out), "vkCreateImage");
	VkMemoryRequirements req;
	vkGetImageMemoryRequirements(s->device, *out, &req);
	if (bind_memory(s, req, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT, mem))
		return 1;
	TRY(vkBindImageMemory(s->device, *out, *mem, 0), "vkBindImageMemory");
	VkImageViewCreateInfo view_info = {
		.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
		.image = *out,
		.viewType = VK_IMAGE_VIEW_TYPE_2D,
		.format = format,
		.subresourceRange = { aspect, 0, 1, 0, 1 },
	};
	TRY(vkCreateImageView(s->device, &view_info, NULL, view), "vkCreateImageView");
	return 0;
}

static int buffer(struct scene *s, VkDeviceSize size, VkBufferUsageFlags usage,
		  VkMemoryPropertyFlags want, VkBuffer *out, VkDeviceMemory *mem)
{
	VkBufferCreateInfo info = {
		.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,
		.size = size,
		.usage = usage,
	};
	TRY(vkCreateBuffer(s->device, &info, NULL, out), "vkCreateBuffer");
	VkMemoryRequirements req;
	vkGetBufferMemoryRequirements(s->device, *out, &req);
	if (bind_memory(s, req, want, mem))
		return 1;
	TRY(vkBindBufferMemory(s->device, *out, *mem, 0), "vkBindBufferMemory");
	return 0;
}

static int shader(struct scene *s, const uint32_t *code, size_t size, VkShaderModule *out)
{
	VkShaderModuleCreateInfo info = {
		.sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
		.codeSize = size,
		.pCode = code,
	};
	TRY(vkCreateShaderModule(s->device, &info, NULL, out), "vkCreateShaderModule");
	return 0;
}

/* The instance, the device and its queue. `honeykrisp` requires Mesa's
 * driver for the AGX. */
static int device(struct scene *s, VkInstance *instance, int honeykrisp)
{
	VkApplicationInfo app = {
		.sType = VK_STRUCTURE_TYPE_APPLICATION_INFO,
		.pApplicationName = NAME,
		.apiVersion = VK_API_VERSION_1_3,
	};
	VkInstanceCreateInfo instance_info = {
		.sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
		.pApplicationInfo = &app,
	};
	TRY(vkCreateInstance(&instance_info, NULL, instance), "vkCreateInstance");
	/* Mesa's driver for the AGX where the loader has it beside others
	 * (Fedora's package has lavapipe too), else the first device. */
	VkPhysicalDevice all[8];
	uint32_t count = 8;
	VkResult r = vkEnumeratePhysicalDevices(*instance, &count, all);
	if ((r != VK_SUCCESS && r != VK_INCOMPLETE) || count < 1)
		return fail("vkEnumeratePhysicalDevices");
	VkPhysicalDeviceDriverProperties driver;
	VkPhysicalDeviceProperties2 props;
	for (uint32_t i = count; i-- > 0;) {
		driver = (VkPhysicalDeviceDriverProperties){
			.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRIVER_PROPERTIES,
		};
		props = (VkPhysicalDeviceProperties2){
			.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2,
			.pNext = &driver,
		};
		vkGetPhysicalDeviceProperties2(all[i], &props);
		s->physical = all[i];
		if (driver.driverID == DRIVER_ID_HONEYKRISP)
			break;
	}
	printf(NAME ": device %s, API %u.%u.%u\n", props.properties.deviceName,
	       VK_API_VERSION_MAJOR(props.properties.apiVersion),
	       VK_API_VERSION_MINOR(props.properties.apiVersion),
	       VK_API_VERSION_PATCH(props.properties.apiVersion));
	printf(NAME ": driver %s (id %d), %s\n", driver.driverName, (int)driver.driverID,
	       driver.driverInfo);
	if (honeykrisp && driver.driverID != DRIVER_ID_HONEYKRISP)
		return fail("the driver of the AGX");
	if (props.properties.apiVersion < VK_API_VERSION_1_3)
		return fail("Vulkan 1.3");
	VkPhysicalDeviceVulkan13Features v13 = {
		.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES,
	};
	VkPhysicalDeviceFeatures2 features = {
		.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2,
		.pNext = &v13,
	};
	vkGetPhysicalDeviceFeatures2(s->physical, &features);
	if (!v13.dynamicRendering || !features.features.occlusionQueryPrecise)
		return fail("dynamicRendering and occlusionQueryPrecise");
	vkGetPhysicalDeviceMemoryProperties(s->physical, &s->memory);

	uint32_t families = 0;
	vkGetPhysicalDeviceQueueFamilyProperties(s->physical, &families, NULL);
	VkQueueFamilyProperties family[8];
	if (families > 8)
		families = 8;
	vkGetPhysicalDeviceQueueFamilyProperties(s->physical, &families, family);
	s->qf = UINT32_MAX;
	for (uint32_t i = 0; i < families; i++)
		if ((family[i].queueFlags & VK_QUEUE_GRAPHICS_BIT) &&
		    (family[i].queueFlags & VK_QUEUE_COMPUTE_BIT)) {
			s->qf = i;
			break;
		}
	if (s->qf == UINT32_MAX)
		return fail("a graphics and compute queue");
	float priority = 1.0f;
	VkDeviceQueueCreateInfo queue_info = {
		.sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,
		.queueFamilyIndex = s->qf,
		.queueCount = 1,
		.pQueuePriorities = &priority,
	};
	VkPhysicalDeviceVulkan13Features want13 = {
		.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES,
		.dynamicRendering = VK_TRUE,
	};
	VkPhysicalDeviceFeatures want = { .occlusionQueryPrecise = VK_TRUE };
	VkDeviceCreateInfo device_info = {
		.sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
		.pNext = &want13,
		.queueCreateInfoCount = 1,
		.pQueueCreateInfos = &queue_info,
		.pEnabledFeatures = &want,
	};
	TRY(vkCreateDevice(s->physical, &device_info, NULL, &s->device), "vkCreateDevice");
	vkGetDeviceQueue(s->device, s->qf, 0, &s->queue);
	printf(NAME ": the device is created\n");
	return 0;
}

static int graphics_pipeline(struct scene *s, VkShaderModule vs, VkShaderModule fs, int blend,
			     VkPipeline *out)
{
	VkPipelineShaderStageCreateInfo stages[2] = {
		{ .sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
		  .stage = VK_SHADER_STAGE_VERTEX_BIT,
		  .module = vs,
		  .pName = "main" },
		{ .sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
		  .stage = VK_SHADER_STAGE_FRAGMENT_BIT,
		  .module = fs,
		  .pName = "main" },
	};
	VkVertexInputBindingDescription binding = { 0, 2 * sizeof(float),
						    VK_VERTEX_INPUT_RATE_VERTEX };
	VkVertexInputAttributeDescription attribute = { 0, 0, VK_FORMAT_R32G32_SFLOAT, 0 };
	VkPipelineVertexInputStateCreateInfo input = {
		.sType = VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO,
		.vertexBindingDescriptionCount = 1,
		.pVertexBindingDescriptions = &binding,
		.vertexAttributeDescriptionCount = 1,
		.pVertexAttributeDescriptions = &attribute,
	};
	VkPipelineInputAssemblyStateCreateInfo assembly = {
		.sType = VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO,
		.topology = VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST,
	};
	VkViewport viewport = { 0, 0, WIDTH, HEIGHT, 0, 1 };
	VkRect2D scissor = { { 0, 0 }, { WIDTH, HEIGHT } };
	VkPipelineViewportStateCreateInfo vp = {
		.sType = VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO,
		.viewportCount = 1,
		.pViewports = &viewport,
		.scissorCount = 1,
		.pScissors = &scissor,
	};
	VkPipelineRasterizationStateCreateInfo raster = {
		.sType = VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO,
		.polygonMode = VK_POLYGON_MODE_FILL,
		.cullMode = VK_CULL_MODE_NONE,
		.lineWidth = 1.0f,
	};
	VkPipelineMultisampleStateCreateInfo ms = {
		.sType = VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO,
		.rasterizationSamples = VK_SAMPLE_COUNT_1_BIT,
	};
	VkPipelineDepthStencilStateCreateInfo ds = {
		.sType = VK_STRUCTURE_TYPE_PIPELINE_DEPTH_STENCIL_STATE_CREATE_INFO,
		.depthTestEnable = VK_TRUE,
		.depthWriteEnable = blend ? VK_FALSE : VK_TRUE,
		.depthCompareOp = VK_COMPARE_OP_LESS,
	};
	VkPipelineColorBlendAttachmentState attachment = {
		.blendEnable = blend ? VK_TRUE : VK_FALSE,
		.srcColorBlendFactor = VK_BLEND_FACTOR_SRC_ALPHA,
		.dstColorBlendFactor = VK_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA,
		.colorBlendOp = VK_BLEND_OP_ADD,
		.srcAlphaBlendFactor = VK_BLEND_FACTOR_ZERO,
		.dstAlphaBlendFactor = VK_BLEND_FACTOR_ONE,
		.alphaBlendOp = VK_BLEND_OP_ADD,
		.colorWriteMask = 0xf,
	};
	VkPipelineColorBlendStateCreateInfo cb = {
		.sType = VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO,
		.attachmentCount = 1,
		.pAttachments = &attachment,
	};
	VkFormat colour_format = VK_FORMAT_R8G8B8A8_UNORM;
	VkPipelineRenderingCreateInfo rendering = {
		.sType = VK_STRUCTURE_TYPE_PIPELINE_RENDERING_CREATE_INFO,
		.colorAttachmentCount = 1,
		.pColorAttachmentFormats = &colour_format,
		.depthAttachmentFormat = VK_FORMAT_D16_UNORM,
	};
	VkGraphicsPipelineCreateInfo info = {
		.sType = VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO,
		.pNext = &rendering,
		.stageCount = 2,
		.pStages = stages,
		.pVertexInputState = &input,
		.pInputAssemblyState = &assembly,
		.pViewportState = &vp,
		.pRasterizationState = &raster,
		.pMultisampleState = &ms,
		.pDepthStencilState = &ds,
		.pColorBlendState = &cb,
		.layout = s->layout,
	};
	TRY(vkCreateGraphicsPipelines(s->device, VK_NULL_HANDLE, 1, &info, NULL, out),
	    "vkCreateGraphicsPipelines");
	return 0;
}

static int setup(struct scene *s)
{
	if (image(s, VK_FORMAT_R8G8B8A8_UNORM, FILL_W, FILL_H,
		  VK_IMAGE_USAGE_STORAGE_BIT | VK_IMAGE_USAGE_SAMPLED_BIT, VK_IMAGE_ASPECT_COLOR_BIT,
		  &s->fill, &s->fill_mem, &s->fill_view) ||
	    image(s, VK_FORMAT_R8G8B8A8_UNORM, WIDTH, HEIGHT,
		  VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT,
		  VK_IMAGE_ASPECT_COLOR_BIT, &s->colour, &s->colour_mem, &s->colour_view) ||
	    image(s, VK_FORMAT_D16_UNORM, WIDTH, HEIGHT, VK_IMAGE_USAGE_DEPTH_STENCIL_ATTACHMENT_BIT,
		  VK_IMAGE_ASPECT_DEPTH_BIT, &s->depth, &s->depth_mem, &s->depth_view))
		return 1;
	VkMemoryPropertyFlags host =
		VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
	if (buffer(s, sizeof(unit_square), VK_BUFFER_USAGE_VERTEX_BUFFER_BIT, host, &s->vbo,
		   &s->vbo_mem) ||
	    buffer(s, 256, VK_BUFFER_USAGE_UNIFORM_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
		   VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT, &s->ubo, &s->ubo_mem) ||
	    buffer(s, WIDTH * HEIGHT * 4, VK_BUFFER_USAGE_TRANSFER_DST_BIT, host, &s->readback,
		   &s->readback_mem))
		return 1;
	void *map;
	TRY(vkMapMemory(s->device, s->vbo_mem, 0, VK_WHOLE_SIZE, 0, &map), "vkMapMemory");
	memcpy(map, unit_square, sizeof(unit_square));
	vkUnmapMemory(s->device, s->vbo_mem);
	TRY(vkMapMemory(s->device, s->readback_mem, 0, VK_WHOLE_SIZE, 0, &s->pixels),
	    "vkMapMemory");

	VkSamplerCreateInfo sampler = {
		.sType = VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO,
		.magFilter = VK_FILTER_NEAREST,
		.minFilter = VK_FILTER_NEAREST,
		.mipmapMode = VK_SAMPLER_MIPMAP_MODE_NEAREST,
		.addressModeU = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
		.addressModeV = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
		.addressModeW = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
	};
	TRY(vkCreateSampler(s->device, &sampler, NULL, &s->sampler), "vkCreateSampler");

	VkDescriptorSetLayoutBinding bindings[3] = {
		{ 0, VK_DESCRIPTOR_TYPE_STORAGE_IMAGE, 1, VK_SHADER_STAGE_COMPUTE_BIT, NULL },
		{ 1, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, VK_SHADER_STAGE_FRAGMENT_BIT,
		  NULL },
		{ 2, VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER, 1, VK_SHADER_STAGE_FRAGMENT_BIT, NULL },
	};
	VkDescriptorSetLayoutCreateInfo set_info = {
		.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
		.bindingCount = 3,
		.pBindings = bindings,
	};
	TRY(vkCreateDescriptorSetLayout(s->device, &set_info, NULL, &s->set_layout),
	    "vkCreateDescriptorSetLayout");
	VkDescriptorPoolSize sizes[3] = {
		{ VK_DESCRIPTOR_TYPE_STORAGE_IMAGE, 1 },
		{ VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1 },
		{ VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER, 1 },
	};
	VkDescriptorPoolCreateInfo pool_info = {
		.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO,
		.maxSets = 1,
		.poolSizeCount = 3,
		.pPoolSizes = sizes,
	};
	TRY(vkCreateDescriptorPool(s->device, &pool_info, NULL, &s->pool), "vkCreateDescriptorPool");
	VkDescriptorSetAllocateInfo alloc = {
		.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
		.descriptorPool = s->pool,
		.descriptorSetCount = 1,
		.pSetLayouts = &s->set_layout,
	};
	TRY(vkAllocateDescriptorSets(s->device, &alloc, &s->set), "vkAllocateDescriptorSets");
	VkDescriptorImageInfo storage = { VK_NULL_HANDLE, s->fill_view, VK_IMAGE_LAYOUT_GENERAL };
	VkDescriptorImageInfo sampled = { s->sampler, s->fill_view, VK_IMAGE_LAYOUT_GENERAL };
	VkDescriptorBufferInfo uniform = { s->ubo, 0, 16 };
	VkWriteDescriptorSet writes[3] = {
		{ .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
		  .dstSet = s->set,
		  .dstBinding = 0,
		  .descriptorCount = 1,
		  .descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE,
		  .pImageInfo = &storage },
		{ .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
		  .dstSet = s->set,
		  .dstBinding = 1,
		  .descriptorCount = 1,
		  .descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
		  .pImageInfo = &sampled },
		{ .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
		  .dstSet = s->set,
		  .dstBinding = 2,
		  .descriptorCount = 1,
		  .descriptorType = VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER,
		  .pBufferInfo = &uniform },
	};
	vkUpdateDescriptorSets(s->device, 3, writes, 0, NULL);

	VkPushConstantRange push = { VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT, 0,
				     sizeof(struct draw) };
	VkPipelineLayoutCreateInfo layout_info = {
		.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
		.setLayoutCount = 1,
		.pSetLayouts = &s->set_layout,
		.pushConstantRangeCount = 1,
		.pPushConstantRanges = &push,
	};
	TRY(vkCreatePipelineLayout(s->device, &layout_info, NULL, &s->layout),
	    "vkCreatePipelineLayout");
	VkShaderModule vs, fs, cs;
	if (shader(s, gz29_scene_vert, sizeof(gz29_scene_vert), &vs) ||
	    shader(s, gz29_scene_frag, sizeof(gz29_scene_frag), &fs) ||
	    shader(s, gz29_scene_comp, sizeof(gz29_scene_comp), &cs))
		return 1;
	VkComputePipelineCreateInfo compute = {
		.sType = VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO,
		.stage = { .sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
			   .stage = VK_SHADER_STAGE_COMPUTE_BIT,
			   .module = cs,
			   .pName = "main" },
		.layout = s->layout,
	};
	TRY(vkCreateComputePipelines(s->device, VK_NULL_HANDLE, 1, &compute, NULL, &s->compute),
	    "vkCreateComputePipelines");
	if (graphics_pipeline(s, vs, fs, 0, &s->opaque) ||
	    graphics_pipeline(s, vs, fs, 1, &s->blend))
		return 1;
	vkDestroyShaderModule(s->device, vs, NULL);
	vkDestroyShaderModule(s->device, fs, NULL);
	vkDestroyShaderModule(s->device, cs, NULL);

	VkQueryPoolCreateInfo query_info = {
		.sType = VK_STRUCTURE_TYPE_QUERY_POOL_CREATE_INFO,
		.queryType = VK_QUERY_TYPE_OCCLUSION,
		.queryCount = 1,
	};
	TRY(vkCreateQueryPool(s->device, &query_info, NULL, &s->queries), "vkCreateQueryPool");
	VkCommandPoolCreateInfo pool = {
		.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
		.flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT,
		.queueFamilyIndex = s->qf,
	};
	TRY(vkCreateCommandPool(s->device, &pool, NULL, &s->commands), "vkCreateCommandPool");
	VkCommandBufferAllocateInfo cb_info = {
		.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
		.commandPool = s->commands,
		.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY,
		.commandBufferCount = 1,
	};
	TRY(vkAllocateCommandBuffers(s->device, &cb_info, &s->cb), "vkAllocateCommandBuffers");
	VkFenceCreateInfo fence = { .sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO };
	TRY(vkCreateFence(s->device, &fence, NULL, &s->fence), "vkCreateFence");
	return 0;
}

static void barrier(VkCommandBuffer cb, VkImage image, VkImageAspectFlags aspect,
		    VkImageLayout from, VkImageLayout to, VkPipelineStageFlags src_stage,
		    VkAccessFlags src, VkPipelineStageFlags dst_stage, VkAccessFlags dst)
{
	VkImageMemoryBarrier b = {
		.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
		.srcAccessMask = src,
		.dstAccessMask = dst,
		.oldLayout = from,
		.newLayout = to,
		.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
		.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
		.image = image,
		.subresourceRange = { aspect, 0, 1, 0, 1 },
	};
	vkCmdPipelineBarrier(cb, src_stage, dst_stage, 0, 0, NULL, 0, NULL, 1, &b);
}

static void begin_pass(struct scene *s, int clear)
{
	VkRenderingAttachmentInfo colour = {
		.sType = VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO,
		.imageView = s->colour_view,
		.imageLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
		.loadOp = clear ? VK_ATTACHMENT_LOAD_OP_CLEAR : VK_ATTACHMENT_LOAD_OP_LOAD,
		.storeOp = VK_ATTACHMENT_STORE_OP_STORE,
		.clearValue.color = { { 0.0f, 0.0f, 0.25f, 1.0f } },
	};
	VkRenderingAttachmentInfo depth = {
		.sType = VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO,
		.imageView = s->depth_view,
		.imageLayout = VK_IMAGE_LAYOUT_DEPTH_ATTACHMENT_OPTIMAL,
		.loadOp = clear ? VK_ATTACHMENT_LOAD_OP_CLEAR : VK_ATTACHMENT_LOAD_OP_LOAD,
		.storeOp = VK_ATTACHMENT_STORE_OP_STORE,
		.clearValue.depthStencil = { 1.0f, 0 },
	};
	VkRenderingInfo info = {
		.sType = VK_STRUCTURE_TYPE_RENDERING_INFO,
		.renderArea = { { 0, 0 }, { WIDTH, HEIGHT } },
		.layerCount = 1,
		.colorAttachmentCount = 1,
		.pColorAttachments = &colour,
		.pDepthAttachment = &depth,
	};
	vkCmdBeginRendering(s->cb, &info);
	VkDeviceSize zero = 0;
	vkCmdBindVertexBuffers(s->cb, 0, 1, &s->vbo, &zero);
	vkCmdBindDescriptorSets(s->cb, VK_PIPELINE_BIND_POINT_GRAPHICS, s->layout, 0, 1, &s->set,
				0, NULL);
}

static void quad(struct scene *s, VkPipeline pipeline, const struct draw *d)
{
	vkCmdBindPipeline(s->cb, VK_PIPELINE_BIND_POINT_GRAPHICS, pipeline);
	vkCmdPushConstants(s->cb, s->layout,
			   VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT, 0,
			   sizeof(*d), d);
	vkCmdDraw(s->cb, 6, 1, 0, 0);
}

static int record(struct scene *s)
{
	VkCommandBuffer cb = s->cb;
	TRY(vkResetCommandBuffer(cb, 0), "vkResetCommandBuffer");
	VkCommandBufferBeginInfo begin = {
		.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
		.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT,
	};
	TRY(vkBeginCommandBuffer(cb, &begin), "vkBeginCommandBuffer");
	vkCmdResetQueryPool(cb, s->queries, 0, 1);

	/* 1. The compute shader fills the texture. */
	barrier(cb, s->fill, VK_IMAGE_ASPECT_COLOR_BIT, VK_IMAGE_LAYOUT_UNDEFINED,
		VK_IMAGE_LAYOUT_GENERAL, VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT, 0,
		VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, VK_ACCESS_SHADER_WRITE_BIT);
	vkCmdBindPipeline(cb, VK_PIPELINE_BIND_POINT_COMPUTE, s->compute);
	vkCmdBindDescriptorSets(cb, VK_PIPELINE_BIND_POINT_COMPUTE, s->layout, 0, 1, &s->set, 0,
				NULL);
	vkCmdDispatch(cb, FILL_W / 8, FILL_H / 8, 1);
	barrier(cb, s->fill, VK_IMAGE_ASPECT_COLOR_BIT, VK_IMAGE_LAYOUT_GENERAL,
		VK_IMAGE_LAYOUT_GENERAL, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
		VK_ACCESS_SHADER_WRITE_BIT, VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT,
		VK_ACCESS_SHADER_READ_BIT);

	/* 2. The quads, the yellow one inside the query. */
	barrier(cb, s->colour, VK_IMAGE_ASPECT_COLOR_BIT, VK_IMAGE_LAYOUT_UNDEFINED,
		VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL, VK_PIPELINE_STAGE_TRANSFER_BIT, 0,
		VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
		VK_ACCESS_COLOR_ATTACHMENT_READ_BIT | VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT);
	barrier(cb, s->depth, VK_IMAGE_ASPECT_DEPTH_BIT, VK_IMAGE_LAYOUT_UNDEFINED,
		VK_IMAGE_LAYOUT_DEPTH_ATTACHMENT_OPTIMAL, VK_PIPELINE_STAGE_LATE_FRAGMENT_TESTS_BIT,
		0, VK_PIPELINE_STAGE_EARLY_FRAGMENT_TESTS_BIT,
		VK_ACCESS_DEPTH_STENCIL_ATTACHMENT_READ_BIT |
			VK_ACCESS_DEPTH_STENCIL_ATTACHMENT_WRITE_BIT);
	begin_pass(s, 1);
	quad(s, s->opaque, &textured_quad);
	vkCmdBeginQuery(cb, s->queries, 0, VK_QUERY_CONTROL_PRECISE_BIT);
	quad(s, s->opaque, &probe_quad);
	vkCmdEndQuery(cb, s->queries, 0);
	quad(s, s->blend, &blended_quad);
	vkCmdEndRendering(cb);

	/* 3. The count into the uniform buffer. */
	vkCmdCopyQueryPoolResults(cb, s->queries, 0, 1, s->ubo, 0, sizeof(uint32_t),
				  VK_QUERY_RESULT_WAIT_BIT);
	VkBufferMemoryBarrier ubo = {
		.sType = VK_STRUCTURE_TYPE_BUFFER_MEMORY_BARRIER,
		.srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT,
		.dstAccessMask = VK_ACCESS_UNIFORM_READ_BIT,
		.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
		.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
		.buffer = s->ubo,
		.size = VK_WHOLE_SIZE,
	};
	VkMemoryBarrier attachments = {
		.sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER,
		.srcAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT |
				 VK_ACCESS_DEPTH_STENCIL_ATTACHMENT_WRITE_BIT,
		.dstAccessMask = VK_ACCESS_COLOR_ATTACHMENT_READ_BIT |
				 VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT |
				 VK_ACCESS_DEPTH_STENCIL_ATTACHMENT_READ_BIT |
				 VK_ACCESS_DEPTH_STENCIL_ATTACHMENT_WRITE_BIT,
	};
	vkCmdPipelineBarrier(cb,
			     VK_PIPELINE_STAGE_TRANSFER_BIT |
				     VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT |
				     VK_PIPELINE_STAGE_LATE_FRAGMENT_TESTS_BIT,
			     VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT |
				     VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT |
				     VK_PIPELINE_STAGE_EARLY_FRAGMENT_TESTS_BIT,
			     0, 1, &attachments, 1, &ubo, 0, NULL);

	/* 4. The indicator, in a second render pass that loads both. */
	begin_pass(s, 0);
	quad(s, s->opaque, &indicator);
	vkCmdEndRendering(cb);

	/* 5. The picture into the buffer that the CPU reads. */
	barrier(cb, s->colour, VK_IMAGE_ASPECT_COLOR_BIT, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
		VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
		VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT,
		VK_ACCESS_TRANSFER_READ_BIT);
	VkBufferImageCopy copy = {
		.imageSubresource = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1 },
		.imageExtent = { WIDTH, HEIGHT, 1 },
	};
	vkCmdCopyImageToBuffer(cb, s->colour, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, s->readback, 1,
			       &copy);
	VkBufferMemoryBarrier host = {
		.sType = VK_STRUCTURE_TYPE_BUFFER_MEMORY_BARRIER,
		.srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT,
		.dstAccessMask = VK_ACCESS_HOST_READ_BIT,
		.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
		.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
		.buffer = s->readback,
		.size = VK_WHOLE_SIZE,
	};
	vkCmdPipelineBarrier(cb, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_HOST_BIT, 0, 0,
			     NULL, 1, &host, 0, NULL);
	TRY(vkEndCommandBuffer(cb), "vkEndCommandBuffer");
	return 0;
}

/* Five frames; the last one's pixels in `pixels`, top row first. */
static int frames(struct scene *s, uint8_t *pixels)
{
	static uint8_t first[WIDTH * HEIGHT * 4];
	for (int frame = 1; frame <= FRAMES; frame++) {
		if (record(s))
			return 1;
		VkSubmitInfo submit = {
			.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO,
			.commandBufferCount = 1,
			.pCommandBuffers = &s->cb,
		};
		uint64_t started = now_us();
		TRY(vkQueueSubmit(s->queue, 1, &submit, s->fence), "vkQueueSubmit");
		TRY(vkWaitForFences(s->device, 1, &s->fence, VK_TRUE, UINT64_MAX),
		    "vkWaitForFences");
		uint64_t took = now_us() - started;
		TRY(vkResetFences(s->device, 1, &s->fence), "vkResetFences");
		uint32_t samples = 0;
		TRY(vkGetQueryPoolResults(s->device, s->queries, 0, 1, sizeof(samples), &samples,
					  sizeof(samples), VK_QUERY_RESULT_WAIT_BIT),
		    "vkGetQueryPoolResults");
		memcpy(pixels, s->pixels, WIDTH * HEIGHT * 4);
		long differ = 0;
		if (frame == 1)
			memcpy(first, pixels, sizeof(first));
		else
			for (size_t i = 0; i < sizeof(first); i++)
				differ += first[i] != pixels[i];
		printf(NAME ": frame %d: %llu us from the submit to the fence, the query %u samples, %ld bytes unlike frame 1\n",
		       frame, (unsigned long long)took, samples, differ);
		if (samples != EXPECT) {
			printf(NAME ": the query read %u samples, not %u\n", samples, EXPECT);
			return 1;
		}
		if (differ)
			return fail("the frame's equality with the first");
	}
	return 0;
}

static void teardown(struct scene *s, VkInstance instance)
{
	VkDevice d = s->device;
	vkDeviceWaitIdle(d);
	vkDestroyFence(d, s->fence, NULL);
	vkDestroyCommandPool(d, s->commands, NULL);
	vkDestroyQueryPool(d, s->queries, NULL);
	vkDestroyPipeline(d, s->compute, NULL);
	vkDestroyPipeline(d, s->opaque, NULL);
	vkDestroyPipeline(d, s->blend, NULL);
	vkDestroyPipelineLayout(d, s->layout, NULL);
	vkDestroyDescriptorPool(d, s->pool, NULL);
	vkDestroyDescriptorSetLayout(d, s->set_layout, NULL);
	vkDestroySampler(d, s->sampler, NULL);
	vkUnmapMemory(d, s->readback_mem);
	VkBuffer buffers[3] = { s->vbo, s->ubo, s->readback };
	VkDeviceMemory buffer_mem[3] = { s->vbo_mem, s->ubo_mem, s->readback_mem };
	for (int i = 0; i < 3; i++) {
		vkDestroyBuffer(d, buffers[i], NULL);
		vkFreeMemory(d, buffer_mem[i], NULL);
	}
	VkImageView views[3] = { s->fill_view, s->colour_view, s->depth_view };
	VkImage images[3] = { s->fill, s->colour, s->depth };
	VkDeviceMemory image_mem[3] = { s->fill_mem, s->colour_mem, s->depth_mem };
	for (int i = 0; i < 3; i++) {
		vkDestroyImageView(d, views[i], NULL);
		vkDestroyImage(d, images[i], NULL);
		vkFreeMemory(d, image_mem[i], NULL);
	}
	vkDestroyDevice(d, NULL);
	vkDestroyInstance(instance, NULL);
}

/* A read-back as a binary PPM, top row first. */
static int write_ppm(const char *path, const uint8_t *pixels)
{
	FILE *f = fopen(path, "wb");
	if (!f)
		return 0;
	fprintf(f, "P6\n%d %d\n255\n", WIDTH, HEIGHT);
	for (int i = 0; i < WIDTH * HEIGHT; i++)
		fwrite(&pixels[i * 4], 1, 3, f);
	return fclose(f) == 0;
}

/* An 8-bit channel in the framebuffer's field for it: m1n1 hands Linux
 * x2r10g10b10 once it has set the mode through the DCP, x8r8g8b8 before. */
static uint32_t channel(uint8_t value, const struct fb_bitfield *field)
{
	uint32_t max = (1u << field->length) - 1;
	return ((value * max + 127) / 255) << field->offset;
}

/* The read-back into the middle of /dev/fb0, top row first. */
static int to_framebuffer(const uint8_t *pixels)
{
	int fb = open("/dev/fb0", O_RDWR | O_CLOEXEC);
	if (fb < 0)
		return fail("open /dev/fb0");
	struct fb_var_screeninfo var;
	struct fb_fix_screeninfo fix;
	if (ioctl(fb, FBIOGET_VSCREENINFO, &var) < 0 || ioctl(fb, FBIOGET_FSCREENINFO, &fix) < 0)
		return fail("the framebuffer's geometry");
	printf(NAME ": /dev/fb0 is %s, %u by %u, %u bits, stride %u, red %u at %u, green %u at %u, blue %u at %u\n",
	       fix.id, var.xres, var.yres, var.bits_per_pixel, fix.line_length, var.red.length,
	       var.red.offset, var.green.length, var.green.offset, var.blue.length,
	       var.blue.offset);
	if (var.bits_per_pixel != 32 || var.xres < WIDTH || var.yres < HEIGHT ||
	    var.red.length < 8 || var.green.length < 8 || var.blue.length < 8)
		return fail("a framebuffer of 32 bits that the picture fits");
	uint8_t *map = mmap(NULL, fix.smem_len, PROT_READ | PROT_WRITE, MAP_SHARED, fb, 0);
	if (map == MAP_FAILED)
		return fail("mmap /dev/fb0");
	unsigned x0 = (var.xres - WIDTH) / 2, y0 = (var.yres - HEIGHT) / 2;
	uint64_t started = now_us();
	for (int row = 0; row < HEIGHT; row++) {
		const uint8_t *src = &pixels[row * WIDTH * 4];
		uint32_t *dst = (uint32_t *)(map + (size_t)(y0 + row) * fix.line_length) + x0;
		for (int x = 0; x < WIDTH; x++)
			dst[x] = channel(src[4 * x], &var.red) |
				 channel(src[4 * x + 1], &var.green) |
				 channel(src[4 * x + 2], &var.blue);
	}
	msync(map, fix.smem_len, MS_SYNC);
	printf(NAME ": the picture is at (%u, %u) of /dev/fb0, %d by %d, copied in %llu us\n",
	       x0, y0, WIDTH, HEIGHT, (unsigned long long)(now_us() - started));
	munmap(map, fix.smem_len);
	close(fb);
	return 0;
}

int main(int argc, char **argv)
{
	const char *path = NULL;
	if (argc == 3 && strcmp(argv[1], "--reference") == 0) {
		path = argv[2];
	} else if (argc != 1) {
		fprintf(stderr, "usage: " NAME " [--reference <file.ppm>]\n");
		return 2;
	}
	struct scene s;
	memset(&s, 0, sizeof(s));
	VkInstance instance;
	if (device(&s, &instance, path == NULL) || setup(&s))
		return 1;
	static uint8_t pixels[WIDTH * HEIGHT * 4];
	if (frames(&s, pixels))
		return 1;
	teardown(&s, instance);
	if (path) {
		if (!write_ppm(path, pixels))
			return fail("the picture file");
		printf(NAME ": the picture of %d by %d is %s\n", WIDTH, HEIGHT, path);
	} else if (to_framebuffer(pixels)) {
		return 1;
	}
	printf(NAME ": done\n");
	return 0;
}
