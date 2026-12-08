/*
 * The Vulkan program of asahi GZ22 (GP-i of GS3 in
 * hv/docs/plans/phase-asahi/GS1-GPU.md): a triangle in the guest through
 * Mesa's Vulkan driver for the AGX, read back, as gz7-tri does through GL.
 * It makes an instance, takes the one physical device (the driver of the
 * ICD file /usr/share/vulkan/icd.d/asahi_icd.json), creates the device and
 * an RGBA8 image of 100 by 70 pixels in linear tiling, bound to memory that
 * the CPU sees. One command buffer clears it in a render pass of dynamic
 * rendering, draws one triangle of one colour (a push constant) from a
 * vertex buffer, and makes the image readable by the host. The program
 * maps the memory and checks points away from the edges (GX5): inside the
 * triangle its colour, outside it the clear colour.
 *
 * Mesa's driver makes the frame a render job: a vertex job whose VDM
 * stream holds the draw, and a fragment job that clears, draws and stores.
 * The triangle is there only if the GPU model walked what this driver
 * writes and drew it with the translated shaders. Written for this repo
 * (C1, D3); it copies nothing of Mesa.
 */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <vulkan/vulkan.h>

#include "gs3-vk.frag.h"
#include "gs3-vk.vert.h"

#define WIDTH 100
#define HEIGHT 70

static const float clear_colour[4] = { 0.25f, 0.5f, 0.75f, 1.0f };
static const uint8_t clear_expect[4] = { 64, 128, 191, 255 };
static const float tri_colour[4] = { 1.0f, 0.0f, 0.5f, 1.0f };
static const uint8_t tri_expect[4] = { 255, 0, 128, 255 };

/* Clip-space x and y of one triangle; Vulkan's rows run down. */
static const float vertices[] = {
	-0.6f, 0.8f, 0.6f, 0.8f, 0.0f, -0.8f,
};

struct point {
	const char *where;
	float x, y;
	int inside;
};

static const struct point points[] = {
	{ "inside the triangle", 0.0f, 0.4f, 1 },
	{ "inside the triangle", 0.0f, -0.3f, 1 },
	{ "inside the triangle", -0.4f, 0.65f, 1 },
	{ "inside the triangle", 0.4f, 0.65f, 1 },
	{ "inside the triangle", 0.0f, 0.7f, 1 },
	{ "outside", -0.95f, -0.9f, 0 },
	{ "outside", 0.95f, -0.9f, 0 },
	{ "outside", -0.6f, -0.3f, 0 },
	{ "outside", 0.6f, -0.3f, 0 },
	{ "outside", 0.0f, 0.95f, 0 },
	{ "outside", -0.9f, 0.9f, 0 },
};

static int check(VkResult r, const char *what)
{
	if (r != VK_SUCCESS) {
		printf("gs3-vk: %s failed (VkResult %d)\n", what, (int)r);
		return 1;
	}
	return 0;
}

#define TRY(call, what)                 \
	do {                            \
		if (check((call), what)) \
			return 1;       \
	} while (0)

static int memory_type(const VkPhysicalDeviceMemoryProperties *props, uint32_t bits,
		       VkMemoryPropertyFlags want)
{
	for (uint32_t i = 0; i < props->memoryTypeCount; i++)
		if ((bits & (1u << i)) && (props->memoryTypes[i].propertyFlags & want) == want)
			return (int)i;
	return -1;
}

static int shader(VkDevice device, const uint32_t *code, size_t size, VkShaderModule *out)
{
	VkShaderModuleCreateInfo info = {
		.sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
		.codeSize = size,
		.pCode = code,
	};
	TRY(vkCreateShaderModule(device, &info, NULL, out), "vkCreateShaderModule");
	return 0;
}

int main(void)
{
	VkApplicationInfo app = {
		.sType = VK_STRUCTURE_TYPE_APPLICATION_INFO,
		.pApplicationName = "gs3-vk",
		.apiVersion = VK_API_VERSION_1_3,
	};
	VkInstanceCreateInfo instance_info = {
		.sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
		.pApplicationInfo = &app,
	};
	VkInstance instance;
	TRY(vkCreateInstance(&instance_info, NULL, &instance), "vkCreateInstance");
	uint32_t count = 0;
	TRY(vkEnumeratePhysicalDevices(instance, &count, NULL), "vkEnumeratePhysicalDevices");
	if (count != 1) {
		printf("gs3-vk: %u physical devices, not one\n", count);
		return 1;
	}
	VkPhysicalDevice physical;
	TRY(vkEnumeratePhysicalDevices(instance, &count, &physical), "vkEnumeratePhysicalDevices");

	VkPhysicalDeviceDriverProperties driver = {
		.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRIVER_PROPERTIES,
	};
	VkPhysicalDeviceProperties2 props = {
		.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2,
		.pNext = &driver,
	};
	vkGetPhysicalDeviceProperties2(physical, &props);
	printf("gs3-vk: device %s, API %u.%u.%u\n", props.properties.deviceName,
	       VK_API_VERSION_MAJOR(props.properties.apiVersion),
	       VK_API_VERSION_MINOR(props.properties.apiVersion),
	       VK_API_VERSION_PATCH(props.properties.apiVersion));
	printf("gs3-vk: driver %s (id %d), %s\n", driver.driverName, (int)driver.driverID,
	       driver.driverInfo);
	if (driver.driverID != VK_DRIVER_ID_MESA_HONEYKRISP) {
		printf("gs3-vk: the driver is not Mesa's for the AGX\n");
		return 1;
	}
	VkFormatProperties format;
	vkGetPhysicalDeviceFormatProperties(physical, VK_FORMAT_R8G8B8A8_UNORM, &format);
	if (!(format.linearTilingFeatures & VK_FORMAT_FEATURE_COLOR_ATTACHMENT_BIT)) {
		printf("gs3-vk: RGBA8 in linear tiling is no colour attachment\n");
		return 1;
	}

	uint32_t families = 0;
	vkGetPhysicalDeviceQueueFamilyProperties(physical, &families, NULL);
	VkQueueFamilyProperties family[8];
	if (families > 8)
		families = 8;
	vkGetPhysicalDeviceQueueFamilyProperties(physical, &families, family);
	uint32_t qf = UINT32_MAX;
	for (uint32_t i = 0; i < families; i++)
		if (family[i].queueFlags & VK_QUEUE_GRAPHICS_BIT) {
			qf = i;
			break;
		}
	if (qf == UINT32_MAX) {
		printf("gs3-vk: no graphics queue\n");
		return 1;
	}
	float priority = 1.0f;
	VkDeviceQueueCreateInfo queue_info = {
		.sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,
		.queueFamilyIndex = qf,
		.queueCount = 1,
		.pQueuePriorities = &priority,
	};
	VkPhysicalDeviceVulkan13Features v13 = {
		.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES,
		.dynamicRendering = VK_TRUE,
		.synchronization2 = VK_TRUE,
	};
	VkDeviceCreateInfo device_info = {
		.sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
		.pNext = &v13,
		.queueCreateInfoCount = 1,
		.pQueueCreateInfos = &queue_info,
	};
	VkDevice device;
	TRY(vkCreateDevice(physical, &device_info, NULL, &device), "vkCreateDevice");
	printf("gs3-vk: the device is created\n");
	VkQueue queue;
	vkGetDeviceQueue(device, qf, 0, &queue);
	VkPhysicalDeviceMemoryProperties memory;
	vkGetPhysicalDeviceMemoryProperties(physical, &memory);
	const VkMemoryPropertyFlags host =
		VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;

	/* The image, linear, in memory the CPU maps. */
	VkImageCreateInfo image_info = {
		.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
		.imageType = VK_IMAGE_TYPE_2D,
		.format = VK_FORMAT_R8G8B8A8_UNORM,
		.extent = { WIDTH, HEIGHT, 1 },
		.mipLevels = 1,
		.arrayLayers = 1,
		.samples = VK_SAMPLE_COUNT_1_BIT,
		.tiling = VK_IMAGE_TILING_LINEAR,
		.usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT,
		.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED,
	};
	VkImage image;
	TRY(vkCreateImage(device, &image_info, NULL, &image), "vkCreateImage");
	VkMemoryRequirements req;
	vkGetImageMemoryRequirements(device, image, &req);
	int type = memory_type(&memory, req.memoryTypeBits, host);
	if (type < 0) {
		printf("gs3-vk: no host-visible memory for the image\n");
		return 1;
	}
	VkMemoryAllocateInfo alloc = {
		.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
		.allocationSize = req.size,
		.memoryTypeIndex = (uint32_t)type,
	};
	VkDeviceMemory image_memory;
	TRY(vkAllocateMemory(device, &alloc, NULL, &image_memory), "vkAllocateMemory");
	TRY(vkBindImageMemory(device, image, image_memory, 0), "vkBindImageMemory");
	VkImageSubresource sub = { .aspectMask = VK_IMAGE_ASPECT_COLOR_BIT };
	VkSubresourceLayout layout;
	vkGetImageSubresourceLayout(device, image, &sub, &layout);
	printf("gs3-vk: linear: offset %llu, row pitch %llu\n", (unsigned long long)layout.offset,
	       (unsigned long long)layout.rowPitch);
	VkImageViewCreateInfo view_info = {
		.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
		.image = image,
		.viewType = VK_IMAGE_VIEW_TYPE_2D,
		.format = VK_FORMAT_R8G8B8A8_UNORM,
		.subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 },
	};
	VkImageView view;
	TRY(vkCreateImageView(device, &view_info, NULL, &view), "vkCreateImageView");

	/* The vertex buffer. */
	VkBufferCreateInfo buffer_info = {
		.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,
		.size = sizeof(vertices),
		.usage = VK_BUFFER_USAGE_VERTEX_BUFFER_BIT,
	};
	VkBuffer vbo;
	TRY(vkCreateBuffer(device, &buffer_info, NULL, &vbo), "vkCreateBuffer");
	vkGetBufferMemoryRequirements(device, vbo, &req);
	type = memory_type(&memory, req.memoryTypeBits, host);
	if (type < 0) {
		printf("gs3-vk: no host-visible memory for the vertex buffer\n");
		return 1;
	}
	alloc.allocationSize = req.size;
	alloc.memoryTypeIndex = (uint32_t)type;
	VkDeviceMemory vbo_memory;
	TRY(vkAllocateMemory(device, &alloc, NULL, &vbo_memory), "vkAllocateMemory");
	TRY(vkBindBufferMemory(device, vbo, vbo_memory, 0), "vkBindBufferMemory");
	void *mapped;
	TRY(vkMapMemory(device, vbo_memory, 0, VK_WHOLE_SIZE, 0, &mapped), "vkMapMemory");
	memcpy(mapped, vertices, sizeof(vertices));
	vkUnmapMemory(device, vbo_memory);

	/* The pipeline. */
	VkShaderModule vs, fs;
	if (shader(device, gs3_vk_vert, sizeof(gs3_vk_vert), &vs) ||
	    shader(device, gs3_vk_frag, sizeof(gs3_vk_frag), &fs))
		return 1;
	VkPushConstantRange range = {
		.stageFlags = VK_SHADER_STAGE_FRAGMENT_BIT,
		.size = sizeof(tri_colour),
	};
	VkPipelineLayoutCreateInfo layout_info = {
		.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
		.pushConstantRangeCount = 1,
		.pPushConstantRanges = &range,
	};
	VkPipelineLayout pipeline_layout;
	TRY(vkCreatePipelineLayout(device, &layout_info, NULL, &pipeline_layout),
	    "vkCreatePipelineLayout");
	VkPipelineShaderStageCreateInfo stages[2] = {
		{ .sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
		  .stage = VK_SHADER_STAGE_VERTEX_BIT, .module = vs, .pName = "main" },
		{ .sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
		  .stage = VK_SHADER_STAGE_FRAGMENT_BIT, .module = fs, .pName = "main" },
	};
	VkVertexInputBindingDescription binding = { 0, 2 * sizeof(float),
						    VK_VERTEX_INPUT_RATE_VERTEX };
	VkVertexInputAttributeDescription attribute = { 0, 0, VK_FORMAT_R32G32_SFLOAT, 0 };
	VkPipelineVertexInputStateCreateInfo vertex_input = {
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
	VkPipelineViewportStateCreateInfo viewport_state = {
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
		.frontFace = VK_FRONT_FACE_COUNTER_CLOCKWISE,
		.lineWidth = 1.0f,
	};
	VkPipelineMultisampleStateCreateInfo multisample = {
		.sType = VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO,
		.rasterizationSamples = VK_SAMPLE_COUNT_1_BIT,
	};
	VkPipelineColorBlendAttachmentState blend_attachment = {
		.colorWriteMask = VK_COLOR_COMPONENT_R_BIT | VK_COLOR_COMPONENT_G_BIT |
				  VK_COLOR_COMPONENT_B_BIT | VK_COLOR_COMPONENT_A_BIT,
	};
	VkPipelineColorBlendStateCreateInfo blend = {
		.sType = VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO,
		.attachmentCount = 1,
		.pAttachments = &blend_attachment,
	};
	VkFormat colour_format = VK_FORMAT_R8G8B8A8_UNORM;
	VkPipelineRenderingCreateInfo rendering_info = {
		.sType = VK_STRUCTURE_TYPE_PIPELINE_RENDERING_CREATE_INFO,
		.colorAttachmentCount = 1,
		.pColorAttachmentFormats = &colour_format,
	};
	VkGraphicsPipelineCreateInfo pipeline_info = {
		.sType = VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO,
		.pNext = &rendering_info,
		.stageCount = 2,
		.pStages = stages,
		.pVertexInputState = &vertex_input,
		.pInputAssemblyState = &assembly,
		.pViewportState = &viewport_state,
		.pRasterizationState = &raster,
		.pMultisampleState = &multisample,
		.pColorBlendState = &blend,
		.layout = pipeline_layout,
	};
	VkPipeline pipeline;
	TRY(vkCreateGraphicsPipelines(device, VK_NULL_HANDLE, 1, &pipeline_info, NULL, &pipeline),
	    "vkCreateGraphicsPipelines");

	/* The commands: to the attachment layout, the render pass with the
	 * clear and the draw, and to the general layout for the host. */
	VkCommandPoolCreateInfo pool_info = {
		.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
		.queueFamilyIndex = qf,
	};
	VkCommandPool pool;
	TRY(vkCreateCommandPool(device, &pool_info, NULL, &pool), "vkCreateCommandPool");
	VkCommandBufferAllocateInfo cb_info = {
		.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
		.commandPool = pool,
		.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY,
		.commandBufferCount = 1,
	};
	VkCommandBuffer cb;
	TRY(vkAllocateCommandBuffers(device, &cb_info, &cb), "vkAllocateCommandBuffers");
	VkCommandBufferBeginInfo begin = {
		.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
		.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT,
	};
	TRY(vkBeginCommandBuffer(cb, &begin), "vkBeginCommandBuffer");
	VkImageMemoryBarrier2 to_attachment = {
		.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2,
		.srcStageMask = VK_PIPELINE_STAGE_2_TOP_OF_PIPE_BIT,
		.dstStageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
		.dstAccessMask = VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT,
		.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED,
		.newLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
		.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
		.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
		.image = image,
		.subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 },
	};
	VkDependencyInfo dep = {
		.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO,
		.imageMemoryBarrierCount = 1,
		.pImageMemoryBarriers = &to_attachment,
	};
	vkCmdPipelineBarrier2(cb, &dep);
	VkRenderingAttachmentInfo colour = {
		.sType = VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO,
		.imageView = view,
		.imageLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
		.loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR,
		.storeOp = VK_ATTACHMENT_STORE_OP_STORE,
	};
	memcpy(colour.clearValue.color.float32, clear_colour, sizeof(clear_colour));
	VkRenderingInfo rendering = {
		.sType = VK_STRUCTURE_TYPE_RENDERING_INFO,
		.renderArea = scissor,
		.layerCount = 1,
		.colorAttachmentCount = 1,
		.pColorAttachments = &colour,
	};
	vkCmdBeginRendering(cb, &rendering);
	vkCmdBindPipeline(cb, VK_PIPELINE_BIND_POINT_GRAPHICS, pipeline);
	vkCmdPushConstants(cb, pipeline_layout, VK_SHADER_STAGE_FRAGMENT_BIT, 0,
			   sizeof(tri_colour), tri_colour);
	VkDeviceSize zero = 0;
	vkCmdBindVertexBuffers(cb, 0, 1, &vbo, &zero);
	vkCmdDraw(cb, 3, 1, 0, 0);
	vkCmdEndRendering(cb);
	VkImageMemoryBarrier2 to_host = to_attachment;
	to_host.srcStageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;
	to_host.srcAccessMask = VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT;
	to_host.dstStageMask = VK_PIPELINE_STAGE_2_HOST_BIT;
	to_host.dstAccessMask = VK_ACCESS_2_HOST_READ_BIT;
	to_host.oldLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL;
	to_host.newLayout = VK_IMAGE_LAYOUT_GENERAL;
	dep.pImageMemoryBarriers = &to_host;
	vkCmdPipelineBarrier2(cb, &dep);
	TRY(vkEndCommandBuffer(cb), "vkEndCommandBuffer");
	VkFenceCreateInfo fence_info = { .sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO };
	VkFence fence;
	TRY(vkCreateFence(device, &fence_info, NULL, &fence), "vkCreateFence");
	VkSubmitInfo submit = {
		.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO,
		.commandBufferCount = 1,
		.pCommandBuffers = &cb,
	};
	TRY(vkQueueSubmit(queue, 1, &submit, fence), "vkQueueSubmit");
	TRY(vkWaitForFences(device, 1, &fence, VK_TRUE, UINT64_MAX), "vkWaitForFences");
	printf("gs3-vk: the frame is done\n");

	/* The read-back. */
	uint8_t *pixels;
	TRY(vkMapMemory(device, image_memory, 0, VK_WHOLE_SIZE, 0, (void **)&pixels),
	    "vkMapMemory");
	pixels += layout.offset;
	long wrong = 0;
	for (unsigned i = 0; i < sizeof(points) / sizeof(points[0]); i++) {
		const struct point *pt = &points[i];
		int x = (int)((pt->x + 1.0f) / 2.0f * WIDTH);
		int y = (int)((pt->y + 1.0f) / 2.0f * HEIGHT);
		const uint8_t *want = pt->inside ? tri_expect : clear_expect;
		const uint8_t *p = &pixels[y * layout.rowPitch + x * 4];
		int same = 1;
		for (int c = 0; c < 4; c++)
			same &= abs((int)p[c] - (int)want[c]) <= 1;
		if (!same) {
			wrong++;
			printf("gs3-vk: linear: (%d, %d) %s is %u %u %u %u, not %u %u %u %u\n", x, y,
			       pt->where, p[0], p[1], p[2], p[3], want[0], want[1], want[2],
			       want[3]);
		}
	}
	long drawn = 0;
	for (int y = 0; y < HEIGHT; y++)
		for (int x = 0; x < WIDTH; x++) {
			const uint8_t *p = &pixels[y * layout.rowPitch + x * 4];
			drawn += abs((int)p[0] - tri_expect[0]) <= 1 &&
				 abs((int)p[1] - tri_expect[1]) <= 1 &&
				 abs((int)p[2] - tri_expect[2]) <= 1;
		}
	printf("gs3-vk: linear: %ld of %u points are wrong, %ld pixels are the triangle's colour\n",
	       wrong, (unsigned)(sizeof(points) / sizeof(points[0])), drawn);
	if (wrong == 0)
		printf("gs3-vk: linear: the triangle is drawn\n");
	vkUnmapMemory(device, image_memory);

	vkDestroyFence(device, fence, NULL);
	vkDestroyCommandPool(device, pool, NULL);
	vkDestroyPipeline(device, pipeline, NULL);
	vkDestroyPipelineLayout(device, pipeline_layout, NULL);
	vkDestroyShaderModule(device, vs, NULL);
	vkDestroyShaderModule(device, fs, NULL);
	vkDestroyBuffer(device, vbo, NULL);
	vkFreeMemory(device, vbo_memory, NULL);
	vkDestroyImageView(device, view, NULL);
	vkDestroyImage(device, image, NULL);
	vkFreeMemory(device, image_memory, NULL);
	vkDestroyDevice(device, NULL);
	vkDestroyInstance(instance, NULL);
	printf("gs3-vk: done\n");
	return wrong != 0;
}
