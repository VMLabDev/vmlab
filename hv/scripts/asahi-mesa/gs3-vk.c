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
 * writes and drew it with the translated shaders.
 *
 * `gs3-vk tex` (asahi GZ23, GP-j) draws a textured, mipmapped quad
 * instead: an RGBA8 texture of 16 by 16 in optimal tiling with three
 * levels, each texel of levels 0 and 2 a colour of its own, written by the
 * CPU through VK_EXT_host_image_copy (no copy on the GPU), is sampled in
 * one draw with two samplers of a descriptor set: the left half of an
 * image of 64 by 64 at level 0 through a nearest sampler that clamps to
 * the edge, the right half at level 2 through a nearest sampler that
 * clamps to a custom border colour (VK_EXT_custom_border_color), whose
 * border the driver emulates through its sampler heap. The CPU reads back
 * every pixel: each is its texel of the level, or the border colour.
 *
 * `gs3-vk pick` (asahi GZ24, GP-j) samples a texture at an offset the
 * thread computes: the device is created with VK_EXT_descriptor_indexing
 * and shaderSampledImageArrayNonUniformIndexing, and one draw over an
 * image of 64 by 64 picks, for each 8 by 8 block, one of 64 combined image
 * samplers of a descriptor array by a value from a storage buffer
 * (`gs3-vk-pick.frag`, `nonuniformEXT`). The 64 textures are the layers of
 * one RGBA8 image of 4 by 4 in optimal tiling, each layer one colour,
 * written by the CPU, each seen through a view of its own. The frame is
 * drawn twice, the second time with other values in the buffer, and the
 * CPU reads back every pixel each time: each is the colour of the layer
 * its block picks.
 *
 * `gs3-vk sparse` (asahi GZ27c, GP-m) takes the sparse paths: an RGBA8
 * image of 256 by 256 with sparse residency, four blocks of 128 by 128,
 * has its top two blocks bound by vkQueueBindSparse. A render pass writes
 * a pattern into all of it, and a second draw reads every texel back
 * through the sparse forms of a fetch and of a sample, writing the texel
 * and its residency code into a linear image: the top half is the
 * pattern and resident, the bottom half zero and not resident (strict
 * non-resident reads). The other two blocks are bound, the pattern
 * written again with another salt, and every texel is read back resident.
 * Then a sparse buffer of four blocks is bound half, in reverse order of
 * the memory, and a compute shader writes its bound words; the rest is
 * bound and the shader writes every word. The CPU reads the words through
 * the memory behind each block.
 *
 * `gs3-vk layers` (asahi GZ26b2b) renders into an RGBA8 image of three
 * layers in optimal tiling through a 2D-array view, in one render pass of
 * three layers: each layer is cleared, and the triangle is drawn three
 * times, each instance into the layer of its index (gl_Layer, which needs
 * shaderOutputLayer) in a colour of that layer. The CPU reads every layer
 * back through VK_EXT_host_image_copy and checks the points of each.
 *
 * `gs3-vk eight` (asahi GZ26b2b) renders into eight RGBA8 images in linear
 * tiling, the eight colour attachments of one render pass, each cleared
 * to a colour of its own and given the triangle in a colour of its own by
 * one fragment shader of eight outputs. The CPU checks the points of each.
 *
 * `gs3-vk samples` (asahi GZ26b2c) renders into an RGBA8 image of 4
 * samples of 64 by 64 in optimal tiling, bound to memory the CPU sees: one
 * render pass clears it and draws the triangle with 4 samples a pixel, and
 * a second render pass loads it and draws a second triangle in a colour of
 * its own. Vulkan reads no multisampled image back to the host, so the CPU
 * reads the image's memory in the layout of the AGX (D3, facts of Mesa's
 * `ail`): GPU-tiled, a pixel one element of its 4 samples side by side,
 * 16 bytes, in tiles of 32 by 32 pixels in raster order with the bits of
 * x and y in turn inside. Every sample of every pixel is checked against
 * the two triangles' cover of the standard location of that sample: the
 * second triangle's colour where it covers it, else the first's, else the
 * clear colour; pixels on the edges hold both. GZ26b2d: a third render
 * pass loads the image and draws over all of it a fragment shader run once
 * per sample (gl_SampleID, sampleRateShading) that reads its sample of the
 * attachment through VK_KHR_dynamic_rendering_local_read and stores it
 * into a storage buffer, a word a sample; every sample is checked through
 * that read as well, and the CPU read stays the reference it must equal.
 * `gs3-vk samples2` is the same of 2 samples, read through the shader
 * alone.
 *
 * `gs3-vk eight32` (asahi GZ26b3) is the same frame into eight RGBA32F
 * images: 128 bytes a pixel, past the 64 of a sample of the tilebuffer, so
 * Mesa's driver spills the last four attachments to memory, which its
 * fragment and background programs write as images. The CPU checks the
 * floats of each point exactly. `gs3-vk blend32` (asahi GZ26b4) blends the
 * triangle into each of the eight, its colour added to the clear, and
 * `gs3-vk samples32` (GZ26b4) draws the eight with 4 samples each, every
 * sample of each point read from the image's memory.
 *
 * `gs3-vk oq` (asahi GZ25b, GP-k) takes the occlusion queries and the
 * draws that the driver's kernels write, in an image of 100 by 70. On a
 * device with occlusionQueryPrecise, multiDrawIndirect and
 * drawIndirectCount: a precise query of a quad over the left half reads
 * back exactly its 3,500 samples (by vkGetQueryPoolResults and by
 * vkCmdCopyQueryPoolResults, the driver's copy kernel), a precise query of
 * a quad outside the frame reads 0, and a query without the precise bit
 * reads nonzero; then vkCmdDrawIndexedIndirectCount with four draws and a
 * count of 2 in a buffer draws the left half and the top right quarter
 * and not the bottom right quarter of draws 2 and 3, so the driver's
 * predicate kernel zeroed them (5,250 samples). On a second device with
 * robustBufferAccess (and robustBufferAccess2 of VK_EXT_robustness2 when
 * the device has it), an indexed draw of 18 indices from an index buffer
 * of 6 draws the left half only, though the memory past the buffer's end
 * holds the indices of the right half: the driver's robust index kernel
 * wrote the draw (3,500 samples). Every pixel of each frame is checked.
 * Written for this repo (C1, D3); it copies nothing of Mesa.
 */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <vulkan/vulkan.h>

#include "gs3-vk-eight.frag.h"
#include "gs3-vk-layer.frag.h"
#include "gs3-vk-layer.vert.h"
#include "gs3-vk-pick.frag.h"
#include "gs3-vk-samples-tri.frag.h"
#include "gs3-vk-samples-two.frag.h"
#include "gs3-vk-samples.frag.h"
#include "gs3-vk-pattern.frag.h"
#include "gs3-vk-sparse.comp.h"
#include "gs3-vk-sparse.frag.h"
#include "gs3-vk-tex.frag.h"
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

static int textured(VkPhysicalDevice physical, VkDevice device, VkQueue queue, uint32_t qf,
		    int pick);
static int sparse_frames(VkPhysicalDevice physical, VkDevice device, VkQueue queue, uint32_t qf);
static int layered_frame(VkPhysicalDevice physical, VkDevice device, VkQueue queue, uint32_t qf);
static int eight_frame(VkPhysicalDevice physical, VkDevice device, VkQueue queue, uint32_t qf,
		       const char *mode);
static int oq_frames(VkPhysicalDevice physical, uint32_t qf);
static int samples_frame(VkPhysicalDevice physical, VkDevice device, VkQueue queue, uint32_t qf,
			 int count);

int main(int argc, char **argv)
{
	int pick = argc > 1 && strcmp(argv[1], "pick") == 0;
	int tex = pick || (argc > 1 && strcmp(argv[1], "tex") == 0);
	const char *what = pick ? "pick" : "tex";
	int sparse = argc > 1 && strcmp(argv[1], "sparse") == 0;
	int layers = argc > 1 && strcmp(argv[1], "layers") == 0;
	int eight = argc > 1 && (strcmp(argv[1], "eight") == 0 || strcmp(argv[1], "eight32") == 0 ||
				 strcmp(argv[1], "blend32") == 0 ||
				 strcmp(argv[1], "samples32") == 0);
	int oq = argc > 1 && strcmp(argv[1], "oq") == 0;
	int samples = argc > 1 && strcmp(argv[1], "samples") == 0 ? 4
		      : argc > 1 && strcmp(argv[1], "samples2") == 0 ? 2
								     : 0;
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
	if (oq) {
		int r = oq_frames(physical, qf);
		vkDestroyInstance(instance, NULL);
		if (r == 0)
			printf("gs3-vk: done\n");
		return r;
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
	/* The textured frame: the texture written by the CPU, and a sampler
	 * with a border colour of its own. */
	VkPhysicalDeviceCustomBorderColorFeaturesEXT border = {
		.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_CUSTOM_BORDER_COLOR_FEATURES_EXT,
	};
	VkPhysicalDeviceHostImageCopyFeaturesEXT host_copy = {
		.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_HOST_IMAGE_COPY_FEATURES_EXT,
		.pNext = &border,
	};
	/* The picked frame: an array of textures indexed by a value the
	 * thread computes (GZ24). */
	VkPhysicalDeviceDescriptorIndexingFeatures indexing = {
		.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DESCRIPTOR_INDEXING_FEATURES,
		.pNext = &host_copy,
	};
	const char *extensions[] = {
		VK_EXT_HOST_IMAGE_COPY_EXTENSION_NAME,
		VK_EXT_CUSTOM_BORDER_COLOR_EXTENSION_NAME,
		VK_EXT_DESCRIPTOR_INDEXING_EXTENSION_NAME,
	};
	/* The layered frame: the layer written by the vertex shader, and the
	 * image read back by the CPU through VK_EXT_host_image_copy. */
	VkPhysicalDeviceVulkan12Features v12 = {
		.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES,
	};
	if (layers) {
		v12.pNext = &host_copy;
		host_copy.pNext = NULL;
		VkPhysicalDeviceFeatures2 features = {
			.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2,
			.pNext = &v12,
		};
		vkGetPhysicalDeviceFeatures2(physical, &features);
		printf("gs3-vk: layers: shaderOutputLayer %u, hostImageCopy %u\n",
		       v12.shaderOutputLayer, host_copy.hostImageCopy);
		if (!v12.shaderOutputLayer || !host_copy.hostImageCopy) {
			printf("gs3-vk: layers: the device lacks a feature of the layered frame\n");
			return 1;
		}
		memset(&v12, 0, sizeof(v12));
		v12.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES;
		v12.shaderOutputLayer = VK_TRUE;
		host_copy.hostImageCopy = VK_TRUE;
		v12.pNext = &host_copy;
		v13.pNext = &v12;
	}
	if (tex) {
		VkPhysicalDeviceFeatures2 features = {
			.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2,
			.pNext = pick ? (void *)&indexing : (void *)&host_copy,
		};
		vkGetPhysicalDeviceFeatures2(physical, &features);
		printf("gs3-vk: %s: hostImageCopy %u, customBorderColors %u, customBorderColorWithoutFormat %u\n",
		       what, host_copy.hostImageCopy, border.customBorderColors,
		       border.customBorderColorWithoutFormat);
		if (!host_copy.hostImageCopy || !border.customBorderColors) {
			printf("gs3-vk: %s: the device lacks a feature of the textured frame\n", what);
			return 1;
		}
		host_copy.hostImageCopy = VK_TRUE;
		border.customBorderColors = VK_TRUE;
		border.customBorderColorWithoutFormat = VK_FALSE;
		v13.pNext = &host_copy;
	}
	if (pick) {
		uint32_t n = 0;
		TRY(vkEnumerateDeviceExtensionProperties(physical, NULL, &n, NULL),
		    "vkEnumerateDeviceExtensionProperties");
		VkExtensionProperties *ext = calloc(n ? n : 1, sizeof(*ext));
		if (!ext)
			return 1;
		TRY(vkEnumerateDeviceExtensionProperties(physical, NULL, &n, ext),
		    "vkEnumerateDeviceExtensionProperties");
		int has = 0;
		for (uint32_t i = 0; i < n; i++)
			has |= strcmp(ext[i].extensionName, VK_EXT_DESCRIPTOR_INDEXING_EXTENSION_NAME) == 0;
		free(ext);
		VkBool32 nonuniform = indexing.shaderSampledImageArrayNonUniformIndexing;
		printf("gs3-vk: pick: VK_EXT_descriptor_indexing %d, shaderSampledImageArrayNonUniformIndexing %u\n",
		       has, nonuniform);
		if (!has || !nonuniform) {
			printf("gs3-vk: pick: the device lacks a feature of the picked frame\n");
			return 1;
		}
		indexing = (VkPhysicalDeviceDescriptorIndexingFeatures){
			.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DESCRIPTOR_INDEXING_FEATURES,
			.pNext = &host_copy,
			.shaderSampledImageArrayNonUniformIndexing = VK_TRUE,
		};
		v13.pNext = &indexing;
	}
	/* The sparse frames: sparse binding, 2D images and buffers with
	 * residency, and the residency code in shaders. */
	VkPhysicalDeviceFeatures2 sparse_features = {
		.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2,
	};
	if (sparse) {
		vkGetPhysicalDeviceFeatures2(physical, &sparse_features);
		VkPhysicalDeviceFeatures *f = &sparse_features.features;
		printf("gs3-vk: sparse: sparseBinding %u, sparseResidencyImage2D %u, sparseResidencyBuffer %u, shaderResourceResidency %u, queue flags 0x%x\n",
		       f->sparseBinding, f->sparseResidencyImage2D, f->sparseResidencyBuffer,
		       f->shaderResourceResidency, family[qf].queueFlags);
		if (!f->sparseBinding || !f->sparseResidencyImage2D || !f->sparseResidencyBuffer ||
		    !f->shaderResourceResidency ||
		    !(family[qf].queueFlags & VK_QUEUE_SPARSE_BINDING_BIT)) {
			printf("gs3-vk: sparse: the device lacks a feature of the sparse frames\n");
			return 1;
		}
		memset(f, 0, sizeof(*f));
		f->sparseBinding = VK_TRUE;
		f->sparseResidencyImage2D = VK_TRUE;
		f->sparseResidencyBuffer = VK_TRUE;
		f->shaderResourceResidency = VK_TRUE;
		sparse_features.pNext = &v13;
	}
	/* The multisampled frame: 2 or 4 samples of a colour attachment, and
	 * its read by local read (GZ26b2d): SampleId, stores from a fragment
	 * shader, and the attachment read as an input attachment. */
	VkPhysicalDeviceDynamicRenderingLocalReadFeaturesKHR local_read = {
		.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DYNAMIC_RENDERING_LOCAL_READ_FEATURES_KHR,
	};
	VkPhysicalDeviceFeatures2 samples_features = {
		.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2,
	};
	const char *samples_extensions[] = { VK_KHR_DYNAMIC_RENDERING_LOCAL_READ_EXTENSION_NAME };
	if (samples) {
		samples_features.pNext = &local_read;
		vkGetPhysicalDeviceFeatures2(physical, &samples_features);
		VkPhysicalDeviceFeatures *f = &samples_features.features;
		VkSampleCountFlags counts = props.properties.limits.framebufferColorSampleCounts;
		printf("gs3-vk: samples: sampleRateShading %u, fragmentStoresAndAtomics %u, dynamicRenderingLocalRead %u, framebufferColorSampleCounts 0x%x\n",
		       f->sampleRateShading, f->fragmentStoresAndAtomics,
		       local_read.dynamicRenderingLocalRead, counts);
		if (!f->sampleRateShading || !f->fragmentStoresAndAtomics ||
		    !local_read.dynamicRenderingLocalRead || !(counts & (VkSampleCountFlags)samples)) {
			printf("gs3-vk: samples: the device lacks a feature of the multisampled frame of %d samples\n",
			       samples);
			return 1;
		}
		memset(f, 0, sizeof(*f));
		f->sampleRateShading = VK_TRUE;
		f->fragmentStoresAndAtomics = VK_TRUE;
		local_read.pNext = &v13;
	}
	VkDeviceCreateInfo device_info = {
		.sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
		.pNext = sparse	   ? (void *)&sparse_features
			 : samples ? (void *)&samples_features
				   : (void *)&v13,
		.queueCreateInfoCount = 1,
		.pQueueCreateInfos = &queue_info,
		.enabledExtensionCount = pick ? 3 : tex ? 2 : layers || samples ? 1 : 0,
		.ppEnabledExtensionNames = samples	   ? samples_extensions
					   : tex || layers ? extensions
							   : NULL,
	};
	VkDevice device;
	TRY(vkCreateDevice(physical, &device_info, NULL, &device), "vkCreateDevice");
	printf("gs3-vk: the device is created\n");
	VkQueue queue;
	vkGetDeviceQueue(device, qf, 0, &queue);
	if (tex || sparse || layers || eight || samples) {
		int r = tex	  ? textured(physical, device, queue, qf, pick)
			: sparse  ? sparse_frames(physical, device, queue, qf)
			: layers  ? layered_frame(physical, device, queue, qf)
			: samples ? samples_frame(physical, device, queue, qf, samples)
				  : eight_frame(physical, device, queue, qf, argv[1]);
		vkDestroyDevice(device, NULL);
		vkDestroyInstance(instance, NULL);
		if (r == 0)
			printf("gs3-vk: done\n");
		return r;
	}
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

/* The textured frame of `gs3-vk tex` (GZ23). */
#define TEX 16
#define LEVELS 3
#define SIDE 64

static const float border_colour[4] = { 0.2f, 0.9f, 0.4f, 1.0f };
static const uint8_t border_expect[4] = { 51, 230, 102, 255 };

/* The texel (i, j) of a level: level 0 and level 2 give each texel a
 * colour of its own, level 1 is grey, so a texel read from the wrong place
 * or the wrong level is a wrong colour. */
static void texel(int level, int i, int j, uint8_t out[4])
{
	switch (level) {
	case 0:
		out[0] = (uint8_t)(i * 16);
		out[1] = (uint8_t)(j * 16);
		out[2] = 128;
		break;
	case 1:
		out[0] = out[1] = out[2] = 128;
		break;
	default:
		out[0] = 255;
		out[1] = (uint8_t)(i * 64);
		out[2] = (uint8_t)(j * 64);
		break;
	}
	out[3] = 255;
}

/* What the fragment shader gives at pixel (x, y), and which of the three
 * it is: 0 a texel of level 0, 2 a texel of level 2, 3 the border. No
 * pixel centre falls on a texel's edge or on the border's. */
static int expect(int x, int y, uint8_t out[4])
{
	float u = ((float)x + 0.5f) / SIDE, v = ((float)y + 0.5f) / SIDE;
	if (u < 0.5f) {
		texel(0, (int)(u * 2.0f * TEX), (int)(v * TEX), out);
		return 0;
	}
	float s = (u - 0.5f) * 3.0f - 0.25f;
	if (s < 0.0f || s >= 1.0f) {
		memcpy(out, border_expect, 4);
		return 3;
	}
	texel(2, (int)(s * (TEX >> 2)), (int)(v * (TEX >> 2)), out);
	return 2;
}

/* The picked frame of `gs3-vk pick` (GZ24): 64 layers of 4 by 4, each one
 * colour, and the element each 8 by 8 block of the image picks in round
 * `round`, with high bits that the shader's `& 63` drops. */
#define PICKS 64
#define PICK_TEX 4

static void pick_colour(int layer, uint8_t out[4])
{
	out[0] = (uint8_t)(layer * 4);
	out[1] = (uint8_t)(255 - layer * 4);
	out[2] = (uint8_t)(layer * 37);
	out[3] = (uint8_t)(255 - layer);
}

static uint32_t pick_value(int block, int round)
{
	return (uint32_t)((block * 37 + 5 + 11 * round) % 48 + 64 * (block % 3));
}

static int buffer(VkPhysicalDevice physical, VkDevice device, VkDeviceSize size,
		  VkBufferUsageFlags usage, const void *data, VkBuffer *out, VkDeviceMemory *mem)
{
	VkPhysicalDeviceMemoryProperties memory;
	vkGetPhysicalDeviceMemoryProperties(physical, &memory);
	VkBufferCreateInfo info = {
		.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,
		.size = size,
		.usage = usage,
	};
	TRY(vkCreateBuffer(device, &info, NULL, out), "vkCreateBuffer");
	VkMemoryRequirements req;
	vkGetBufferMemoryRequirements(device, *out, &req);
	int type = memory_type(&memory, req.memoryTypeBits,
			       VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT |
				       VK_MEMORY_PROPERTY_HOST_COHERENT_BIT);
	if (type < 0) {
		printf("gs3-vk: tex: no host-visible memory for a buffer\n");
		return 1;
	}
	VkMemoryAllocateInfo alloc = {
		.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
		.allocationSize = req.size,
		.memoryTypeIndex = (uint32_t)type,
	};
	TRY(vkAllocateMemory(device, &alloc, NULL, mem), "vkAllocateMemory");
	TRY(vkBindBufferMemory(device, *out, *mem, 0), "vkBindBufferMemory");
	void *mapped;
	TRY(vkMapMemory(device, *mem, 0, VK_WHOLE_SIZE, 0, &mapped), "vkMapMemory");
	memcpy(mapped, data, (size_t)size);
	vkUnmapMemory(device, *mem);
	return 0;
}

static int textured(VkPhysicalDevice physical, VkDevice device, VkQueue queue, uint32_t qf,
		    int pick)
{
	const char *what = pick ? "pick" : "tex";
	const uint32_t side = pick ? PICK_TEX : TEX, levels_n = pick ? 1 : LEVELS;
	const uint32_t layers = pick ? PICKS : 1;
	VkPhysicalDeviceMemoryProperties memory;
	vkGetPhysicalDeviceMemoryProperties(physical, &memory);
	const VkMemoryPropertyFlags host =
		VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
	PFN_vkTransitionImageLayoutEXT transition =
		(PFN_vkTransitionImageLayoutEXT)vkGetDeviceProcAddr(device, "vkTransitionImageLayoutEXT");
	PFN_vkCopyMemoryToImageEXT copy =
		(PFN_vkCopyMemoryToImageEXT)vkGetDeviceProcAddr(device, "vkCopyMemoryToImageEXT");
	if (!transition || !copy) {
		printf("gs3-vk: tex: no entry points of VK_EXT_host_image_copy\n");
		return 1;
	}

	/* The texture, optimal tiling, three levels, written by the CPU. */
	VkImageCreateInfo tex_info = {
		.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
		.imageType = VK_IMAGE_TYPE_2D,
		.format = VK_FORMAT_R8G8B8A8_UNORM,
		.extent = { side, side, 1 },
		.mipLevels = levels_n,
		.arrayLayers = layers,
		.samples = VK_SAMPLE_COUNT_1_BIT,
		.tiling = VK_IMAGE_TILING_OPTIMAL,
		.usage = VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_HOST_TRANSFER_BIT_EXT,
		.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED,
	};
	VkImage texture;
	TRY(vkCreateImage(device, &tex_info, NULL, &texture), "vkCreateImage (texture)");
	VkMemoryRequirements req;
	vkGetImageMemoryRequirements(device, texture, &req);
	int type = memory_type(&memory, req.memoryTypeBits, host);
	if (type < 0)
		type = memory_type(&memory, req.memoryTypeBits, 0);
	if (type < 0) {
		printf("gs3-vk: tex: no memory for the texture\n");
		return 1;
	}
	VkMemoryAllocateInfo alloc = {
		.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
		.allocationSize = req.size,
		.memoryTypeIndex = (uint32_t)type,
	};
	VkDeviceMemory texture_memory;
	TRY(vkAllocateMemory(device, &alloc, NULL, &texture_memory), "vkAllocateMemory (texture)");
	TRY(vkBindImageMemory(device, texture, texture_memory, 0), "vkBindImageMemory (texture)");
	VkHostImageLayoutTransitionInfoEXT to_general = {
		.sType = VK_STRUCTURE_TYPE_HOST_IMAGE_LAYOUT_TRANSITION_INFO_EXT,
		.image = texture,
		.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED,
		.newLayout = VK_IMAGE_LAYOUT_GENERAL,
		.subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, levels_n, 0, layers },
	};
	TRY(transition(device, 1, &to_general), "vkTransitionImageLayoutEXT");
	static uint8_t levels[LEVELS][TEX * TEX * 4];
	static uint8_t picked[PICKS][PICK_TEX * PICK_TEX * 4];
	VkMemoryToImageCopyEXT regions[PICKS];
	for (int l = 0; pick && l < PICKS; l++) {
		for (int t = 0; t < PICK_TEX * PICK_TEX; t++)
			pick_colour(l, &picked[l][t * 4]);
		regions[l] = (VkMemoryToImageCopyEXT){
			.sType = VK_STRUCTURE_TYPE_MEMORY_TO_IMAGE_COPY_EXT,
			.pHostPointer = picked[l],
			.imageSubresource = { VK_IMAGE_ASPECT_COLOR_BIT, 0, (uint32_t)l, 1 },
			.imageExtent = { PICK_TEX, PICK_TEX, 1 },
		};
	}
	for (int l = 0; !pick && l < LEVELS; l++) {
		int side = TEX >> l;
		for (int j = 0; j < side; j++)
			for (int i = 0; i < side; i++)
				texel(l, i, j, &levels[l][(j * side + i) * 4]);
		regions[l] = (VkMemoryToImageCopyEXT){
			.sType = VK_STRUCTURE_TYPE_MEMORY_TO_IMAGE_COPY_EXT,
			.pHostPointer = levels[l],
			.imageSubresource = { VK_IMAGE_ASPECT_COLOR_BIT, (uint32_t)l, 0, 1 },
			.imageExtent = { (uint32_t)side, (uint32_t)side, 1 },
		};
	}
	VkCopyMemoryToImageInfoEXT copy_info = {
		.sType = VK_STRUCTURE_TYPE_COPY_MEMORY_TO_IMAGE_INFO_EXT,
		.dstImage = texture,
		.dstImageLayout = VK_IMAGE_LAYOUT_GENERAL,
		.regionCount = pick ? PICKS : LEVELS,
		.pRegions = regions,
	};
	TRY(copy(device, &copy_info), "vkCopyMemoryToImageEXT");
	if (pick)
		printf("gs3-vk: pick: %d layers written by the host, %llu bytes\n", PICKS,
		       (unsigned long long)req.size);
	else
		printf("gs3-vk: tex: %d levels written by the host, %llu bytes\n", LEVELS,
		       (unsigned long long)req.size);
	/* One view for the textured frame, one for each layer for the
	 * picked one. */
	VkImageView views[PICKS];
	for (uint32_t l = 0; l < layers; l++) {
		VkImageViewCreateInfo tex_view_info = {
			.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
			.image = texture,
			.viewType = VK_IMAGE_VIEW_TYPE_2D,
			.format = VK_FORMAT_R8G8B8A8_UNORM,
			.subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, levels_n, l, 1 },
		};
		TRY(vkCreateImageView(device, &tex_view_info, NULL, &views[l]),
		    "vkCreateImageView (texture)");
	}
	VkImageView texture_view = views[0];

	/* The two samplers. */
	VkSamplerCreateInfo near_info = {
		.sType = VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO,
		.magFilter = VK_FILTER_NEAREST,
		.minFilter = VK_FILTER_NEAREST,
		.mipmapMode = VK_SAMPLER_MIPMAP_MODE_NEAREST,
		.addressModeU = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
		.addressModeV = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
		.addressModeW = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
		.minLod = 0.0f,
		.maxLod = 0.0f,
	};
	VkSampler near;
	TRY(vkCreateSampler(device, &near_info, NULL, &near), "vkCreateSampler (nearest)");
	VkSamplerCustomBorderColorCreateInfoEXT custom = {
		.sType = VK_STRUCTURE_TYPE_SAMPLER_CUSTOM_BORDER_COLOR_CREATE_INFO_EXT,
		.format = VK_FORMAT_R8G8B8A8_UNORM,
	};
	memcpy(custom.customBorderColor.float32, border_colour, sizeof(border_colour));
	VkSamplerCreateInfo border_info = near_info;
	border_info.pNext = &custom;
	border_info.addressModeU = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_BORDER;
	border_info.addressModeV = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_BORDER;
	border_info.addressModeW = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_BORDER;
	border_info.borderColor = VK_BORDER_COLOR_FLOAT_CUSTOM_EXT;
	border_info.maxLod = VK_LOD_CLAMP_NONE;
	VkSampler bordered;
	TRY(vkCreateSampler(device, &border_info, NULL, &bordered), "vkCreateSampler (border)");

	/* The descriptor set: the texture and the two samplers. */
	VkDescriptorSetLayoutBinding set_bindings[3] = {
		{ 0, VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE, 1, VK_SHADER_STAGE_FRAGMENT_BIT, NULL },
		{ 1, VK_DESCRIPTOR_TYPE_SAMPLER, 1, VK_SHADER_STAGE_FRAGMENT_BIT, NULL },
		{ 2, VK_DESCRIPTOR_TYPE_SAMPLER, 1, VK_SHADER_STAGE_FRAGMENT_BIT, NULL },
	};
	/* The picked frame's: 64 combined image samplers at binding 4 and the
	 * storage buffer of the picks at binding 5, as `gs3-vk-pick.frag`. */
	VkDescriptorSetLayoutBinding pick_bindings[2] = {
		{ 4, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, PICKS, VK_SHADER_STAGE_FRAGMENT_BIT,
		  NULL },
		{ 5, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1, VK_SHADER_STAGE_FRAGMENT_BIT, NULL },
	};
	VkDescriptorSetLayoutCreateInfo set_layout_info = {
		.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
		.bindingCount = pick ? 2 : 3,
		.pBindings = pick ? pick_bindings : set_bindings,
	};
	VkDescriptorSetLayout set_layout;
	TRY(vkCreateDescriptorSetLayout(device, &set_layout_info, NULL, &set_layout),
	    "vkCreateDescriptorSetLayout");
	VkDescriptorPoolSize sizes[2] = {
		{ VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE, 1 },
		{ VK_DESCRIPTOR_TYPE_SAMPLER, 2 },
	};
	VkDescriptorPoolSize pick_sizes[2] = {
		{ VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, PICKS },
		{ VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1 },
	};
	VkDescriptorPoolCreateInfo pool_info = {
		.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO,
		.maxSets = 1,
		.poolSizeCount = 2,
		.pPoolSizes = pick ? pick_sizes : sizes,
	};
	VkDescriptorPool descriptor_pool;
	TRY(vkCreateDescriptorPool(device, &pool_info, NULL, &descriptor_pool),
	    "vkCreateDescriptorPool");
	VkDescriptorSetAllocateInfo set_alloc = {
		.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
		.descriptorPool = descriptor_pool,
		.descriptorSetCount = 1,
		.pSetLayouts = &set_layout,
	};
	VkDescriptorSet set;
	TRY(vkAllocateDescriptorSets(device, &set_alloc, &set), "vkAllocateDescriptorSets");
	VkDescriptorImageInfo image_desc = { VK_NULL_HANDLE, texture_view, VK_IMAGE_LAYOUT_GENERAL };
	VkDescriptorImageInfo near_desc = { near, VK_NULL_HANDLE, VK_IMAGE_LAYOUT_UNDEFINED };
	VkDescriptorImageInfo border_desc = { bordered, VK_NULL_HANDLE, VK_IMAGE_LAYOUT_UNDEFINED };
	VkWriteDescriptorSet writes[3] = {
		{ .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, .dstSet = set, .dstBinding = 0,
		  .descriptorCount = 1, .descriptorType = VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE,
		  .pImageInfo = &image_desc },
		{ .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, .dstSet = set, .dstBinding = 1,
		  .descriptorCount = 1, .descriptorType = VK_DESCRIPTOR_TYPE_SAMPLER,
		  .pImageInfo = &near_desc },
		{ .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, .dstSet = set, .dstBinding = 2,
		  .descriptorCount = 1, .descriptorType = VK_DESCRIPTOR_TYPE_SAMPLER,
		  .pImageInfo = &border_desc },
	};
	/* The picks: 64 words, one for each block, and the buffer the CPU
	 * changes between the two rounds. */
	uint32_t picks[PICKS];
	for (int b = 0; b < PICKS; b++)
		picks[b] = pick_value(b, 0);
	VkBuffer pick_buffer = VK_NULL_HANDLE;
	VkDeviceMemory pick_memory = VK_NULL_HANDLE;
	if (pick) {
		if (buffer(physical, device, sizeof(picks), VK_BUFFER_USAGE_STORAGE_BUFFER_BIT, picks,
			   &pick_buffer, &pick_memory))
			return 1;
		VkDescriptorImageInfo elements[PICKS];
		for (int l = 0; l < PICKS; l++)
			elements[l] = (VkDescriptorImageInfo){ near, views[l], VK_IMAGE_LAYOUT_GENERAL };
		VkDescriptorBufferInfo pick_desc = { pick_buffer, 0, VK_WHOLE_SIZE };
		VkWriteDescriptorSet pick_writes[2] = {
			{ .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, .dstSet = set,
			  .dstBinding = 4, .descriptorCount = PICKS,
			  .descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
			  .pImageInfo = elements },
			{ .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, .dstSet = set,
			  .dstBinding = 5, .descriptorCount = 1,
			  .descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
			  .pBufferInfo = &pick_desc },
		};
		vkUpdateDescriptorSets(device, 2, pick_writes, 0, NULL);
	} else {
		vkUpdateDescriptorSets(device, 3, writes, 0, NULL);
	}

	/* The target, linear, in memory the CPU maps (F4 of GZ22). */
	VkImageCreateInfo image_info = {
		.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
		.imageType = VK_IMAGE_TYPE_2D,
		.format = VK_FORMAT_R8G8B8A8_UNORM,
		.extent = { SIDE, SIDE, 1 },
		.mipLevels = 1,
		.arrayLayers = 1,
		.samples = VK_SAMPLE_COUNT_1_BIT,
		.tiling = VK_IMAGE_TILING_LINEAR,
		.usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT,
		.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED,
	};
	VkImage image;
	TRY(vkCreateImage(device, &image_info, NULL, &image), "vkCreateImage");
	vkGetImageMemoryRequirements(device, image, &req);
	type = memory_type(&memory, req.memoryTypeBits, host);
	if (type < 0) {
		printf("gs3-vk: tex: no host-visible memory for the image\n");
		return 1;
	}
	alloc.allocationSize = req.size;
	alloc.memoryTypeIndex = (uint32_t)type;
	VkDeviceMemory image_memory;
	TRY(vkAllocateMemory(device, &alloc, NULL, &image_memory), "vkAllocateMemory");
	TRY(vkBindImageMemory(device, image, image_memory, 0), "vkBindImageMemory");
	VkImageSubresource sub = { .aspectMask = VK_IMAGE_ASPECT_COLOR_BIT };
	VkSubresourceLayout layout;
	vkGetImageSubresourceLayout(device, image, &sub, &layout);
	VkImageViewCreateInfo view_info = {
		.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
		.image = image,
		.viewType = VK_IMAGE_VIEW_TYPE_2D,
		.format = VK_FORMAT_R8G8B8A8_UNORM,
		.subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 },
	};
	VkImageView view;
	TRY(vkCreateImageView(device, &view_info, NULL, &view), "vkCreateImageView");

	/* Two triangles over the whole image. */
	static const float quad[] = {
		-1.0f, -1.0f, 1.0f, -1.0f, -1.0f, 1.0f, 1.0f, -1.0f, 1.0f, 1.0f, -1.0f, 1.0f,
	};
	VkBuffer vbo;
	VkDeviceMemory vbo_memory;
	if (buffer(physical, device, sizeof(quad), VK_BUFFER_USAGE_VERTEX_BUFFER_BIT, quad, &vbo,
		   &vbo_memory))
		return 1;

	/* The pipeline. */
	VkShaderModule vs, fs;
	if (shader(device, gs3_vk_vert, sizeof(gs3_vk_vert), &vs) ||
	    (pick ? shader(device, gs3_vk_pick_frag, sizeof(gs3_vk_pick_frag), &fs)
		  : shader(device, gs3_vk_tex_frag, sizeof(gs3_vk_tex_frag), &fs)))
		return 1;
	VkPipelineLayoutCreateInfo layout_info = {
		.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
		.setLayoutCount = 1,
		.pSetLayouts = &set_layout,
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
	VkViewport viewport = { 0, 0, SIDE, SIDE, 0, 1 };
	VkRect2D scissor = { { 0, 0 }, { SIDE, SIDE } };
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

	/* The commands. */
	VkCommandPoolCreateInfo cpool_info = {
		.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
		.queueFamilyIndex = qf,
	};
	VkCommandPool pool;
	TRY(vkCreateCommandPool(device, &cpool_info, NULL, &pool), "vkCreateCommandPool");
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
		.flags = pick ? 0 : VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT,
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
	vkCmdBindDescriptorSets(cb, VK_PIPELINE_BIND_POINT_GRAPHICS, pipeline_layout, 0, 1, &set, 0,
				NULL);
	VkDeviceSize zero = 0;
	vkCmdBindVertexBuffers(cb, 0, 1, &vbo, &zero);
	vkCmdDraw(cb, 6, 1, 0, 0);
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
	long wrong = 0;
	for (int round = 0; round < (pick ? 2 : 1); round++) {
		if (round) {
			/* The second round: other picks, the same commands. */
			for (int b = 0; b < PICKS; b++)
				picks[b] = pick_value(b, round);
			void *mapped;
			TRY(vkMapMemory(device, pick_memory, 0, VK_WHOLE_SIZE, 0, &mapped), "vkMapMemory");
			memcpy(mapped, picks, sizeof(picks));
			vkUnmapMemory(device, pick_memory);
			TRY(vkResetFences(device, 1, &fence), "vkResetFences");
		}
		struct timespec t0, t1;
		clock_gettime(CLOCK_MONOTONIC, &t0);
		TRY(vkQueueSubmit(queue, 1, &submit, fence), "vkQueueSubmit");
		TRY(vkWaitForFences(device, 1, &fence, VK_TRUE, UINT64_MAX), "vkWaitForFences");
		clock_gettime(CLOCK_MONOTONIC, &t1);
		double ms = (double)(t1.tv_sec - t0.tv_sec) * 1e3 + (double)(t1.tv_nsec - t0.tv_nsec) / 1e6;
		if (pick)
			printf("gs3-vk: pick: frame %d is done\n", round);
		else
			printf("gs3-vk: tex: the frame is done\n");
		/* The time of the frame, submit to fence, as the guest sees it. */
		printf("gs3-vk: %s: frame %d took %.3f ms\n", what, round, ms);

		/* The read-back of every pixel. */
		uint8_t *pixels;
		TRY(vkMapMemory(device, image_memory, 0, VK_WHOLE_SIZE, 0, (void **)&pixels),
		    "vkMapMemory");
		pixels += layout.offset;
		long kinds[4] = { 0, 0, 0, 0 }, frame_wrong = 0, layers_seen[PICKS] = { 0 };
		for (int y = 0; y < SIDE; y++)
			for (int x = 0; x < SIDE; x++) {
				uint8_t want[4];
				int kind = 0;
				if (pick) {
					int layer = (int)(picks[(y / 8) * 8 + x / 8] & 63);
					pick_colour(layer, want);
					layers_seen[layer] = 1;
				} else {
					kind = expect(x, y, want);
				}
				const uint8_t *p = &pixels[y * layout.rowPitch + x * 4];
				int same = 1;
				for (int c = 0; c < 4; c++)
					same &= abs((int)p[c] - (int)want[c]) <= 1;
				if (same) {
					kinds[kind]++;
					continue;
				}
				if (frame_wrong < 12)
					printf("gs3-vk: %s: (%d, %d) is %u %u %u %u, not %u %u %u %u\n", what, x,
					       y, p[0], p[1], p[2], p[3], want[0], want[1], want[2], want[3]);
				frame_wrong++;
			}
		wrong += frame_wrong;
		if (pick) {
			int distinct = 0;
			for (int l = 0; l < PICKS; l++)
				distinct += layers_seen[l] != 0;
			printf("gs3-vk: pick: frame %d: %ld of %d pixels are wrong, %d distinct textures picked\n",
			       round, frame_wrong, SIDE * SIDE, distinct);
		} else {
			printf("gs3-vk: tex: %ld of %d pixels are wrong: %ld are texels of level 0, %ld of level 2, %ld the border colour\n",
			       frame_wrong, SIDE * SIDE, kinds[0], kinds[2], kinds[3]);
		}
		vkUnmapMemory(device, image_memory);
	}
	if (wrong == 0)
		printf(pick ? "gs3-vk: pick: the picked quad is drawn\n"
			    : "gs3-vk: tex: the textured quad is drawn\n");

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
	vkDestroyDescriptorPool(device, descriptor_pool, NULL);
	vkDestroyDescriptorSetLayout(device, set_layout, NULL);
	vkDestroySampler(device, near, NULL);
	vkDestroySampler(device, bordered, NULL);
	for (uint32_t l = 0; l < layers; l++)
		vkDestroyImageView(device, views[l], NULL);
	if (pick) {
		vkDestroyBuffer(device, pick_buffer, NULL);
		vkFreeMemory(device, pick_memory, NULL);
	}
	vkDestroyImage(device, texture, NULL);
	vkFreeMemory(device, texture_memory, NULL);
	return wrong != 0;
}

/* The sparse frames of `gs3-vk sparse` (GZ27c). */
#define SPARSE_SIDE 256
#define SPARSE_BLOCKS 4

static const float sparse_salt[2] = { 0.25f, 0.75f };
static const uint8_t sparse_salt_expect[2] = { 64, 191 };

/* A graphics pipeline of the vertex shader of gs3-vk and `frag` over a
 * frame of `width` by `height` into one RGBA8 attachment. */
static int sparse_pipeline(VkDevice device, VkShaderModule vs, VkShaderModule fs,
			   VkPipelineLayout layout, uint32_t width, uint32_t height,
			   VkPipeline *out)
{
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
	VkViewport viewport = { 0, 0, (float)width, (float)height, 0, 1 };
	VkRect2D scissor = { { 0, 0 }, { width, height } };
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
	VkGraphicsPipelineCreateInfo info = {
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
		.layout = layout,
	};
	TRY(vkCreateGraphicsPipelines(device, VK_NULL_HANDLE, 1, &info, NULL, out),
	    "vkCreateGraphicsPipelines (sparse)");
	return 0;
}

/* A layout transition of the colour of `image` between two stages. */
static void sparse_barrier(VkCommandBuffer cb, VkImage image, VkImageLayout from,
			   VkImageLayout to, VkPipelineStageFlags2 src, VkAccessFlags2 src_access,
			   VkPipelineStageFlags2 dst, VkAccessFlags2 dst_access)
{
	VkImageMemoryBarrier2 barrier = {
		.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2,
		.srcStageMask = src,
		.srcAccessMask = src_access,
		.dstStageMask = dst,
		.dstAccessMask = dst_access,
		.oldLayout = from,
		.newLayout = to,
		.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
		.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
		.image = image,
		.subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 },
	};
	VkDependencyInfo dep = {
		.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO,
		.imageMemoryBarrierCount = 1,
		.pImageMemoryBarriers = &barrier,
	};
	vkCmdPipelineBarrier2(cb, &dep);
}

/* One render pass of one draw of six vertices into `view`. */
static void sparse_draw(VkCommandBuffer cb, VkImageView view, VkPipeline pipeline, VkBuffer vbo)
{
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
		.renderArea = { { 0, 0 }, { SPARSE_SIDE, SPARSE_SIDE } },
		.layerCount = 1,
		.colorAttachmentCount = 1,
		.pColorAttachments = &colour,
	};
	vkCmdBeginRendering(cb, &rendering);
	vkCmdBindPipeline(cb, VK_PIPELINE_BIND_POINT_GRAPHICS, pipeline);
	VkDeviceSize zero = 0;
	vkCmdBindVertexBuffers(cb, 0, 1, &vbo, &zero);
	vkCmdDraw(cb, 6, 1, 0, 0);
	vkCmdEndRendering(cb);
}

/* Submits `cb` and waits for it. */
static int sparse_submit(VkDevice device, VkQueue queue, VkCommandBuffer cb, VkFence fence)
{
	VkSubmitInfo submit = {
		.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO,
		.commandBufferCount = 1,
		.pCommandBuffers = &cb,
	};
	TRY(vkResetFences(device, 1, &fence), "vkResetFences");
	TRY(vkQueueSubmit(queue, 1, &submit, fence), "vkQueueSubmit");
	TRY(vkWaitForFences(device, 1, &fence, VK_TRUE, UINT64_MAX), "vkWaitForFences");
	return 0;
}

/* Binds what `info` names and waits for the bind. */
static int sparse_bind(VkDevice device, VkQueue queue, const VkBindSparseInfo *info, VkFence fence)
{
	TRY(vkResetFences(device, 1, &fence), "vkResetFences");
	TRY(vkQueueBindSparse(queue, 1, info, fence), "vkQueueBindSparse");
	TRY(vkWaitForFences(device, 1, &fence, VK_TRUE, UINT64_MAX), "vkWaitForFences (bind)");
	return 0;
}

/* The word that the compute shader writes at `i` in a round of `salt`. */
static uint32_t sparse_word(uint32_t i, uint32_t salt)
{
	return i * 2654435761u + salt;
}

static int sparse_frames(VkPhysicalDevice physical, VkDevice device, VkQueue queue, uint32_t qf)
{
	VkPhysicalDeviceMemoryProperties memory;
	vkGetPhysicalDeviceMemoryProperties(physical, &memory);
	const VkMemoryPropertyFlags host =
		VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;

	/* The sparse image: four blocks of the standard 2D shape. */
	const VkImageUsageFlags usage =
		VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT;
	uint32_t count = 1;
	VkSparseImageFormatProperties format;
	vkGetPhysicalDeviceSparseImageFormatProperties(physical, VK_FORMAT_R8G8B8A8_UNORM,
						       VK_IMAGE_TYPE_2D, VK_SAMPLE_COUNT_1_BIT, usage,
						       VK_IMAGE_TILING_OPTIMAL, &count, &format);
	if (count != 1) {
		printf("gs3-vk: sparse: %u sparse formats of RGBA8, not one\n", count);
		return 1;
	}
	printf("gs3-vk: sparse: the block of RGBA8 is %u by %u, flags 0x%x\n",
	       format.imageGranularity.width, format.imageGranularity.height, format.flags);
	if (format.imageGranularity.width != SPARSE_SIDE / 2 ||
	    format.imageGranularity.height != SPARSE_SIDE / 2) {
		printf("gs3-vk: sparse: the block is not the standard 128 by 128\n");
		return 1;
	}
	VkImageCreateInfo image_info = {
		.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
		.flags = VK_IMAGE_CREATE_SPARSE_BINDING_BIT | VK_IMAGE_CREATE_SPARSE_RESIDENCY_BIT,
		.imageType = VK_IMAGE_TYPE_2D,
		.format = VK_FORMAT_R8G8B8A8_UNORM,
		.extent = { SPARSE_SIDE, SPARSE_SIDE, 1 },
		.mipLevels = 1,
		.arrayLayers = 1,
		.samples = VK_SAMPLE_COUNT_1_BIT,
		.tiling = VK_IMAGE_TILING_OPTIMAL,
		.usage = usage,
		.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED,
	};
	VkImage image;
	TRY(vkCreateImage(device, &image_info, NULL, &image), "vkCreateImage (sparse)");
	VkMemoryRequirements req;
	vkGetImageMemoryRequirements(device, image, &req);
	VkSparseImageMemoryRequirements sparse_req[4];
	count = 4;
	vkGetImageSparseMemoryRequirements(device, image, &count, sparse_req);
	printf("gs3-vk: sparse: image: %llu bytes, alignment %llu, %u sparse requirements, the first of aspect 0x%x, mip tail from level %u\n",
	       (unsigned long long)req.size, (unsigned long long)req.alignment, count,
	       count ? sparse_req[0].formatProperties.aspectMask : 0,
	       count ? sparse_req[0].imageMipTailFirstLod : 0);
	if (count != 1 || sparse_req[0].formatProperties.aspectMask != VK_IMAGE_ASPECT_COLOR_BIT ||
	    sparse_req[0].imageMipTailFirstLod < 1) {
		printf("gs3-vk: sparse: the image needs more than its colour blocks\n");
		return 1;
	}
	const VkDeviceSize block = 65536;
	if (req.alignment > block || req.size > SPARSE_BLOCKS * block) {
		printf("gs3-vk: sparse: the image is not four blocks of 64 KiB\n");
		return 1;
	}
	int type = memory_type(&memory, req.memoryTypeBits, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT);
	if (type < 0)
		type = memory_type(&memory, req.memoryTypeBits, 0);
	if (type < 0) {
		printf("gs3-vk: sparse: no memory for the image\n");
		return 1;
	}
	VkMemoryAllocateInfo alloc = {
		.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
		.allocationSize = SPARSE_BLOCKS * block,
		.memoryTypeIndex = (uint32_t)type,
	};
	VkDeviceMemory image_memory;
	TRY(vkAllocateMemory(device, &alloc, NULL, &image_memory), "vkAllocateMemory (sparse)");
	VkSparseImageMemoryBind image_binds[SPARSE_BLOCKS];
	for (int b = 0; b < SPARSE_BLOCKS; b++)
		image_binds[b] = (VkSparseImageMemoryBind){
			.subresource = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 0 },
			.offset = { (b % 2) * (SPARSE_SIDE / 2), (b / 2) * (SPARSE_SIDE / 2), 0 },
			.extent = { SPARSE_SIDE / 2, SPARSE_SIDE / 2, 1 },
			.memory = image_memory,
			.memoryOffset = (VkDeviceSize)b * block,
		};
	VkImageViewCreateInfo view_info = {
		.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
		.image = image,
		.viewType = VK_IMAGE_VIEW_TYPE_2D,
		.format = VK_FORMAT_R8G8B8A8_UNORM,
		.subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 },
	};
	VkImageView view;
	TRY(vkCreateImageView(device, &view_info, NULL, &view), "vkCreateImageView (sparse)");
	VkSamplerCreateInfo sampler_info = {
		.sType = VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO,
		.magFilter = VK_FILTER_NEAREST,
		.minFilter = VK_FILTER_NEAREST,
		.mipmapMode = VK_SAMPLER_MIPMAP_MODE_NEAREST,
		.addressModeU = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
		.addressModeV = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
		.addressModeW = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
	};
	VkSampler sampler;
	TRY(vkCreateSampler(device, &sampler_info, NULL, &sampler), "vkCreateSampler (sparse)");

	/* The target of the sampling frame, linear, in memory the CPU maps. */
	VkImageCreateInfo target_info = image_info;
	target_info.flags = 0;
	target_info.tiling = VK_IMAGE_TILING_LINEAR;
	target_info.usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT;
	VkImage target;
	TRY(vkCreateImage(device, &target_info, NULL, &target), "vkCreateImage (target)");
	vkGetImageMemoryRequirements(device, target, &req);
	type = memory_type(&memory, req.memoryTypeBits, host);
	if (type < 0) {
		printf("gs3-vk: sparse: no host-visible memory for the target\n");
		return 1;
	}
	alloc.allocationSize = req.size;
	alloc.memoryTypeIndex = (uint32_t)type;
	VkDeviceMemory target_memory;
	TRY(vkAllocateMemory(device, &alloc, NULL, &target_memory), "vkAllocateMemory (target)");
	TRY(vkBindImageMemory(device, target, target_memory, 0), "vkBindImageMemory (target)");
	VkImageSubresource sub = { .aspectMask = VK_IMAGE_ASPECT_COLOR_BIT };
	VkSubresourceLayout layout;
	vkGetImageSubresourceLayout(device, target, &sub, &layout);
	view_info.image = target;
	VkImageView target_view;
	TRY(vkCreateImageView(device, &view_info, NULL, &target_view), "vkCreateImageView (target)");

	static const float quad[] = {
		-1.0f, -1.0f, 1.0f, -1.0f, -1.0f, 1.0f, 1.0f, -1.0f, 1.0f, 1.0f, -1.0f, 1.0f,
	};
	VkBuffer vbo;
	VkDeviceMemory vbo_memory;
	if (buffer(physical, device, sizeof(quad), VK_BUFFER_USAGE_VERTEX_BUFFER_BIT, quad, &vbo,
		   &vbo_memory))
		return 1;

	/* The descriptor sets: the sparse image with its sampler for the
	 * sampling frame, the sparse buffer for the compute shader. */
	VkDescriptorSetLayoutBinding tex_binding = {
		0, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, VK_SHADER_STAGE_FRAGMENT_BIT, NULL
	};
	VkDescriptorSetLayoutBinding buf_binding = {
		0, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1, VK_SHADER_STAGE_COMPUTE_BIT, NULL
	};
	VkDescriptorSetLayoutCreateInfo set_layout_info = {
		.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
		.bindingCount = 1,
		.pBindings = &tex_binding,
	};
	VkDescriptorSetLayout tex_layout, buf_layout;
	TRY(vkCreateDescriptorSetLayout(device, &set_layout_info, NULL, &tex_layout),
	    "vkCreateDescriptorSetLayout (texture)");
	set_layout_info.pBindings = &buf_binding;
	TRY(vkCreateDescriptorSetLayout(device, &set_layout_info, NULL, &buf_layout),
	    "vkCreateDescriptorSetLayout (buffer)");
	VkDescriptorPoolSize sizes[2] = {
		{ VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1 },
		{ VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1 },
	};
	VkDescriptorPoolCreateInfo pool_info = {
		.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO,
		.maxSets = 2,
		.poolSizeCount = 2,
		.pPoolSizes = sizes,
	};
	VkDescriptorPool descriptor_pool;
	TRY(vkCreateDescriptorPool(device, &pool_info, NULL, &descriptor_pool),
	    "vkCreateDescriptorPool");
	VkDescriptorSetLayout set_layouts[2] = { tex_layout, buf_layout };
	VkDescriptorSetAllocateInfo set_alloc = {
		.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
		.descriptorPool = descriptor_pool,
		.descriptorSetCount = 2,
		.pSetLayouts = set_layouts,
	};
	VkDescriptorSet sets[2];
	TRY(vkAllocateDescriptorSets(device, &set_alloc, sets), "vkAllocateDescriptorSets");
	VkDescriptorImageInfo image_desc = { sampler, view, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL };
	VkWriteDescriptorSet write = {
		.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
		.dstSet = sets[0],
		.dstBinding = 0,
		.descriptorCount = 1,
		.descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
		.pImageInfo = &image_desc,
	};
	vkUpdateDescriptorSets(device, 1, &write, 0, NULL);

	/* The two graphics pipelines. */
	VkShaderModule vs, pattern_fs, sample_fs, cs;
	if (shader(device, gs3_vk_vert, sizeof(gs3_vk_vert), &vs) ||
	    shader(device, gs3_vk_pattern_frag, sizeof(gs3_vk_pattern_frag), &pattern_fs) ||
	    shader(device, gs3_vk_sparse_frag, sizeof(gs3_vk_sparse_frag), &sample_fs) ||
	    shader(device, gs3_vk_sparse_comp, sizeof(gs3_vk_sparse_comp), &cs))
		return 1;
	VkPushConstantRange salt_range = {
		.stageFlags = VK_SHADER_STAGE_FRAGMENT_BIT,
		.size = sizeof(float),
	};
	VkPipelineLayoutCreateInfo layout_info = {
		.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
		.pushConstantRangeCount = 1,
		.pPushConstantRanges = &salt_range,
	};
	VkPipelineLayout pattern_layout, sample_layout, compute_layout;
	TRY(vkCreatePipelineLayout(device, &layout_info, NULL, &pattern_layout),
	    "vkCreatePipelineLayout (pattern)");
	VkPipelineLayoutCreateInfo sample_layout_info = {
		.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
		.setLayoutCount = 1,
		.pSetLayouts = &tex_layout,
	};
	TRY(vkCreatePipelineLayout(device, &sample_layout_info, NULL, &sample_layout),
	    "vkCreatePipelineLayout (sample)");
	VkPushConstantRange word_range = {
		.stageFlags = VK_SHADER_STAGE_COMPUTE_BIT,
		.size = sizeof(uint32_t),
	};
	VkPipelineLayoutCreateInfo compute_layout_info = {
		.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
		.setLayoutCount = 1,
		.pSetLayouts = &buf_layout,
		.pushConstantRangeCount = 1,
		.pPushConstantRanges = &word_range,
	};
	TRY(vkCreatePipelineLayout(device, &compute_layout_info, NULL, &compute_layout),
	    "vkCreatePipelineLayout (compute)");
	VkPipeline pattern_pipeline, sample_pipeline, compute_pipeline;
	if (sparse_pipeline(device, vs, pattern_fs, pattern_layout, SPARSE_SIDE, SPARSE_SIDE,
			    &pattern_pipeline) ||
	    sparse_pipeline(device, vs, sample_fs, sample_layout, SPARSE_SIDE, SPARSE_SIDE,
			    &sample_pipeline))
		return 1;
	VkComputePipelineCreateInfo compute_info = {
		.sType = VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO,
		.stage = { .sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
			   .stage = VK_SHADER_STAGE_COMPUTE_BIT, .module = cs, .pName = "main" },
		.layout = compute_layout,
	};
	TRY(vkCreateComputePipelines(device, VK_NULL_HANDLE, 1, &compute_info, NULL,
				     &compute_pipeline),
	    "vkCreateComputePipelines");

	VkCommandPoolCreateInfo cpool_info = {
		.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
		.flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT,
		.queueFamilyIndex = qf,
	};
	VkCommandPool pool;
	TRY(vkCreateCommandPool(device, &cpool_info, NULL, &pool), "vkCreateCommandPool");
	VkCommandBufferAllocateInfo cb_info = {
		.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
		.commandPool = pool,
		.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY,
		.commandBufferCount = 1,
	};
	VkCommandBuffer cb;
	TRY(vkAllocateCommandBuffers(device, &cb_info, &cb), "vkAllocateCommandBuffers");
	VkFenceCreateInfo fence_info = { .sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO };
	VkFence fence;
	TRY(vkCreateFence(device, &fence_info, NULL, &fence), "vkCreateFence");
	VkCommandBufferBeginInfo begin = {
		.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
		.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT,
	};
	uint8_t *pixels;
	TRY(vkMapMemory(device, target_memory, 0, VK_WHOLE_SIZE, 0, (void **)&pixels),
	    "vkMapMemory (target)");
	pixels += layout.offset;

	/* Two rounds: the top half bound, then all of it. */
	long failed = 0;
	for (int round = 0; round < 2; round++) {
		VkSparseImageMemoryBindInfo image_bind = {
			.image = image,
			.bindCount = 2,
			.pBinds = &image_binds[2 * round],
		};
		VkBindSparseInfo bind_info = {
			.sType = VK_STRUCTURE_TYPE_BIND_SPARSE_INFO,
			.imageBindCount = 1,
			.pImageBinds = &image_bind,
		};
		if (sparse_bind(device, queue, &bind_info, fence))
			return 1;
		printf("gs3-vk: sparse: round %d: %d of %d blocks bound\n", round + 1,
		       2 * (round + 1), SPARSE_BLOCKS);
		TRY(vkResetCommandBuffer(cb, 0), "vkResetCommandBuffer");
		TRY(vkBeginCommandBuffer(cb, &begin), "vkBeginCommandBuffer");
		sparse_barrier(cb, image, VK_IMAGE_LAYOUT_UNDEFINED,
			       VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
			       VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT, 0,
			       VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
			       VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT);
		vkCmdPushConstants(cb, pattern_layout, VK_SHADER_STAGE_FRAGMENT_BIT, 0, sizeof(float),
				   &sparse_salt[round]);
		sparse_draw(cb, view, pattern_pipeline, vbo);
		sparse_barrier(cb, image, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
			       VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
			       VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
			       VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT,
			       VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT,
			       VK_ACCESS_2_SHADER_SAMPLED_READ_BIT);
		sparse_barrier(cb, target, VK_IMAGE_LAYOUT_UNDEFINED,
			       VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
			       VK_PIPELINE_STAGE_2_HOST_BIT, 0,
			       VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
			       VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT);
		vkCmdBindDescriptorSets(cb, VK_PIPELINE_BIND_POINT_GRAPHICS, sample_layout, 0, 1,
					&sets[0], 0, NULL);
		sparse_draw(cb, target_view, sample_pipeline, vbo);
		sparse_barrier(cb, target, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
			       VK_IMAGE_LAYOUT_GENERAL,
			       VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
			       VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT, VK_PIPELINE_STAGE_2_HOST_BIT,
			       VK_ACCESS_2_HOST_READ_BIT);
		TRY(vkEndCommandBuffer(cb), "vkEndCommandBuffer");
		if (sparse_submit(device, queue, cb, fence))
			return 1;
		long wrong = 0, resident = 0, absent = 0;
		for (int y = 0; y < SPARSE_SIDE; y++)
			for (int x = 0; x < SPARSE_SIDE; x++) {
				/* Round 1 has the top half bound, round 2 all. */
				int bound = round == 1 || y < SPARSE_SIDE / 2;
				uint8_t want[4] = { 0, 0, 0, 0 };
				if (bound) {
					want[0] = (uint8_t)x;
					want[1] = (uint8_t)y;
					want[2] = sparse_salt_expect[round];
					want[3] = 255;
				}
				const uint8_t *p = &pixels[y * layout.rowPitch + x * 4];
				int same = 1;
				for (int c = 0; c < 4; c++)
					same &= abs((int)p[c] - (int)want[c]) <= 1;
				if (same) {
					if (bound)
						resident++;
					else
						absent++;
					continue;
				}
				if (wrong < 12)
					printf("gs3-vk: sparse: round %d: (%d, %d) is %u %u %u %u, not %u %u %u %u\n",
					       round + 1, x, y, p[0], p[1], p[2], p[3], want[0],
					       want[1], want[2], want[3]);
				wrong++;
			}
		printf("gs3-vk: sparse: round %d: %ld of %d pixels are wrong: %ld resident, %ld not resident\n",
		       round + 1, wrong, SPARSE_SIDE * SPARSE_SIDE, resident, absent);
		failed += wrong;
	}
	vkUnmapMemory(device, target_memory);

	/* The sparse buffer: four blocks, bound half and then all, each
	 * buffer block b at memory block 3 - b. */
	VkBufferCreateInfo buffer_info = {
		.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,
		.flags = VK_BUFFER_CREATE_SPARSE_BINDING_BIT | VK_BUFFER_CREATE_SPARSE_RESIDENCY_BIT,
		.size = SPARSE_BLOCKS * block,
		.usage = VK_BUFFER_USAGE_STORAGE_BUFFER_BIT,
	};
	VkBuffer words;
	TRY(vkCreateBuffer(device, &buffer_info, NULL, &words), "vkCreateBuffer (sparse)");
	vkGetBufferMemoryRequirements(device, words, &req);
	printf("gs3-vk: sparse: buffer: %llu bytes, alignment %llu\n", (unsigned long long)req.size,
	       (unsigned long long)req.alignment);
	if (req.alignment > block || block % req.alignment != 0 ||
	    req.size != SPARSE_BLOCKS * block) {
		printf("gs3-vk: sparse: the buffer is not four blocks of 64 KiB\n");
		return 1;
	}
	type = memory_type(&memory, req.memoryTypeBits, host);
	if (type < 0) {
		printf("gs3-vk: sparse: no host-visible memory for the buffer\n");
		return 1;
	}
	alloc.allocationSize = SPARSE_BLOCKS * block;
	alloc.memoryTypeIndex = (uint32_t)type;
	VkDeviceMemory words_memory;
	TRY(vkAllocateMemory(device, &alloc, NULL, &words_memory), "vkAllocateMemory (buffer)");
	uint32_t *mapped;
	TRY(vkMapMemory(device, words_memory, 0, VK_WHOLE_SIZE, 0, (void **)&mapped),
	    "vkMapMemory (buffer)");
	memset(mapped, 0, SPARSE_BLOCKS * block);
	VkSparseMemoryBind buffer_binds[SPARSE_BLOCKS];
	for (int b = 0; b < SPARSE_BLOCKS; b++)
		buffer_binds[b] = (VkSparseMemoryBind){
			.resourceOffset = (VkDeviceSize)b * block,
			.size = block,
			.memory = words_memory,
			.memoryOffset = (VkDeviceSize)(SPARSE_BLOCKS - 1 - b) * block,
		};
	VkDescriptorBufferInfo buffer_desc = { words, 0, VK_WHOLE_SIZE };
	write.dstSet = sets[1];
	write.descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
	write.pImageInfo = NULL;
	write.pBufferInfo = &buffer_desc;
	vkUpdateDescriptorSets(device, 1, &write, 0, NULL);
	const uint32_t per_block = (uint32_t)(block / sizeof(uint32_t));
	for (int round = 0; round < 2; round++) {
		VkSparseBufferMemoryBindInfo buffer_bind = {
			.buffer = words,
			.bindCount = 2,
			.pBinds = &buffer_binds[2 * round],
		};
		VkBindSparseInfo bind_info = {
			.sType = VK_STRUCTURE_TYPE_BIND_SPARSE_INFO,
			.bufferBindCount = 1,
			.pBufferBinds = &buffer_bind,
		};
		if (sparse_bind(device, queue, &bind_info, fence))
			return 1;
		/* Round 1 writes the two bound blocks, round 2 all four. */
		uint32_t n = 2 * (uint32_t)(round + 1) * per_block, salt = 0x5a5a0000u + (uint32_t)round;
		TRY(vkResetCommandBuffer(cb, 0), "vkResetCommandBuffer");
		TRY(vkBeginCommandBuffer(cb, &begin), "vkBeginCommandBuffer");
		vkCmdBindPipeline(cb, VK_PIPELINE_BIND_POINT_COMPUTE, compute_pipeline);
		vkCmdBindDescriptorSets(cb, VK_PIPELINE_BIND_POINT_COMPUTE, compute_layout, 0, 1,
					&sets[1], 0, NULL);
		vkCmdPushConstants(cb, compute_layout, VK_SHADER_STAGE_COMPUTE_BIT, 0,
				   sizeof(uint32_t), &salt);
		vkCmdDispatch(cb, n / 64, 1, 1);
		VkMemoryBarrier2 to_host = {
			.sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER_2,
			.srcStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT,
			.srcAccessMask = VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT,
			.dstStageMask = VK_PIPELINE_STAGE_2_HOST_BIT,
			.dstAccessMask = VK_ACCESS_2_HOST_READ_BIT,
		};
		VkDependencyInfo dep = {
			.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO,
			.memoryBarrierCount = 1,
			.pMemoryBarriers = &to_host,
		};
		vkCmdPipelineBarrier2(cb, &dep);
		TRY(vkEndCommandBuffer(cb), "vkEndCommandBuffer");
		if (sparse_submit(device, queue, cb, fence))
			return 1;
		long wrong = 0;
		for (uint32_t i = 0; i < n; i++) {
			uint32_t b = i / per_block;
			uint32_t got = mapped[(SPARSE_BLOCKS - 1 - b) * per_block + i % per_block];
			if (got == sparse_word(i, salt))
				continue;
			if (wrong < 12)
				printf("gs3-vk: sparse: buffer %d: word %u (block %u) is 0x%08x, not 0x%08x\n",
				       round + 1, i, b, got, sparse_word(i, salt));
			wrong++;
		}
		/* Round 1 leaves the memory of the unbound blocks as it was. */
		long stray = 0;
		if (round == 0)
			for (uint32_t i = 0; i < 2 * per_block; i++)
				stray += mapped[i] != 0;
		printf("gs3-vk: sparse: buffer %d: %ld of %u words are wrong, %ld words of unbound memory written\n",
		       round + 1, wrong, n, stray);
		failed += wrong + stray;
	}
	vkUnmapMemory(device, words_memory);
	if (failed == 0)
		printf("gs3-vk: sparse: the sparse image and buffer are right\n");

	vkDestroyFence(device, fence, NULL);
	vkDestroyCommandPool(device, pool, NULL);
	vkDestroyPipeline(device, pattern_pipeline, NULL);
	vkDestroyPipeline(device, sample_pipeline, NULL);
	vkDestroyPipeline(device, compute_pipeline, NULL);
	vkDestroyPipelineLayout(device, pattern_layout, NULL);
	vkDestroyPipelineLayout(device, sample_layout, NULL);
	vkDestroyPipelineLayout(device, compute_layout, NULL);
	vkDestroyShaderModule(device, vs, NULL);
	vkDestroyShaderModule(device, pattern_fs, NULL);
	vkDestroyShaderModule(device, sample_fs, NULL);
	vkDestroyShaderModule(device, cs, NULL);
	vkDestroyDescriptorPool(device, descriptor_pool, NULL);
	vkDestroyDescriptorSetLayout(device, tex_layout, NULL);
	vkDestroyDescriptorSetLayout(device, buf_layout, NULL);
	vkDestroyBuffer(device, words, NULL);
	vkFreeMemory(device, words_memory, NULL);
	vkDestroyBuffer(device, vbo, NULL);
	vkFreeMemory(device, vbo_memory, NULL);
	vkDestroyImageView(device, target_view, NULL);
	vkDestroyImage(device, target, NULL);
	vkFreeMemory(device, target_memory, NULL);
	vkDestroySampler(device, sampler, NULL);
	vkDestroyImageView(device, view, NULL);
	vkDestroyImage(device, image, NULL);
	vkFreeMemory(device, image_memory, NULL);
	return failed != 0;
}

/* The frames of asahi GZ26b2b: `gs3-vk layers` and `gs3-vk eight`, and of
 * GZ26b3: `gs3-vk eight32`. */
#define LAYERS 3
#define LSIDE 64
#define EIGHT 8

static uint8_t unorm(float f)
{
	return (uint8_t)(f * 255.0f + 0.5f);
}

static int near4(const uint8_t *p, const uint8_t *want)
{
	int same = 1;
	for (int c = 0; c < 4; c++)
		same &= abs((int)p[c] - (int)want[c]) <= 1;
	return same;
}

/* Whether frame_pipeline's attachments blend, each the sum of the shader's
 * colour and the attachment's (`gs3-vk blend32`, asahi GZ26b4). */
static int frame_blend;

/* A pipeline of the triangle of `vertices` with `vs` and `fs` into `count`
 * colour attachments of `formats`, over a framebuffer of `w` by `h`, of
 * `samples` samples, with the set of `set` when it is not null. */
static int frame_pipeline(VkDevice device, VkShaderModule vs, VkShaderModule fs, uint32_t count,
			  const VkFormat *formats, uint32_t w, uint32_t h,
			  VkSampleCountFlagBits samples, VkDescriptorSetLayout set,
			  VkPipelineLayout *layout, VkPipeline *pipeline)
{
	VkPipelineLayoutCreateInfo layout_info = {
		.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
		.setLayoutCount = set != VK_NULL_HANDLE,
		.pSetLayouts = &set,
	};
	TRY(vkCreatePipelineLayout(device, &layout_info, NULL, layout), "vkCreatePipelineLayout");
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
	VkViewport viewport = { 0, 0, (float)w, (float)h, 0, 1 };
	VkRect2D scissor = { { 0, 0 }, { w, h } };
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
		.rasterizationSamples = samples,
	};
	VkPipelineColorBlendAttachmentState blends[EIGHT];
	for (uint32_t i = 0; i < EIGHT; i++)
		blends[i] = (VkPipelineColorBlendAttachmentState){
			.blendEnable = frame_blend,
			.srcColorBlendFactor = VK_BLEND_FACTOR_ONE,
			.dstColorBlendFactor = VK_BLEND_FACTOR_ONE,
			.colorBlendOp = VK_BLEND_OP_ADD,
			.srcAlphaBlendFactor = VK_BLEND_FACTOR_ONE,
			.dstAlphaBlendFactor = VK_BLEND_FACTOR_ONE,
			.alphaBlendOp = VK_BLEND_OP_ADD,
			.colorWriteMask = VK_COLOR_COMPONENT_R_BIT | VK_COLOR_COMPONENT_G_BIT |
					  VK_COLOR_COMPONENT_B_BIT | VK_COLOR_COMPONENT_A_BIT,
		};
	VkPipelineColorBlendStateCreateInfo blend = {
		.sType = VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO,
		.attachmentCount = count,
		.pAttachments = blends,
	};
	VkPipelineRenderingCreateInfo rendering_info = {
		.sType = VK_STRUCTURE_TYPE_PIPELINE_RENDERING_CREATE_INFO,
		.colorAttachmentCount = count,
		.pColorAttachmentFormats = formats,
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
		.layout = *layout,
	};
	TRY(vkCreateGraphicsPipelines(device, VK_NULL_HANDLE, 1, &pipeline_info, NULL, pipeline),
	    "vkCreateGraphicsPipelines");
	return 0;
}

/* Record `record`'s commands into one command buffer, submit it and wait. */
static int submit_one(VkDevice device, VkQueue queue, uint32_t qf,
		      void (*record)(VkCommandBuffer, void *), void *data)
{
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
	record(cb, data);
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
	vkDestroyFence(device, fence, NULL);
	vkDestroyCommandPool(device, pool, NULL);
	return 0;
}

/* The render pass of a frame: `count` attachments of `images` and `views`
 * to the attachment layout (every layer), cleared to `clears`, the
 * triangle drawn `instances` times, and to the general layout for the
 * host. */
struct frame {
	uint32_t count, layers, instances, w, h;
	const VkImage *images;
	const VkImageView *views;
	const float (*clears)[4];
	VkPipeline pipeline;
	VkBuffer vbo;
};

static void record_frame(VkCommandBuffer cb, void *data)
{
	const struct frame *f = data;
	VkImageMemoryBarrier2 barriers[EIGHT];
	VkRenderingAttachmentInfo colours[EIGHT];
	for (uint32_t i = 0; i < f->count; i++) {
		barriers[i] = (VkImageMemoryBarrier2){
			.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2,
			.srcStageMask = VK_PIPELINE_STAGE_2_TOP_OF_PIPE_BIT,
			.dstStageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
			.dstAccessMask = VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT,
			.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED,
			.newLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
			.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
			.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
			.image = f->images[i],
			.subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, f->layers },
		};
		colours[i] = (VkRenderingAttachmentInfo){
			.sType = VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO,
			.imageView = f->views[i],
			.imageLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
			.loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR,
			.storeOp = VK_ATTACHMENT_STORE_OP_STORE,
		};
		memcpy(colours[i].clearValue.color.float32, f->clears[i], sizeof(f->clears[i]));
	}
	VkDependencyInfo dep = {
		.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO,
		.imageMemoryBarrierCount = f->count,
		.pImageMemoryBarriers = barriers,
	};
	vkCmdPipelineBarrier2(cb, &dep);
	VkRenderingInfo rendering = {
		.sType = VK_STRUCTURE_TYPE_RENDERING_INFO,
		.renderArea = { { 0, 0 }, { f->w, f->h } },
		.layerCount = f->layers,
		.colorAttachmentCount = f->count,
		.pColorAttachments = colours,
	};
	vkCmdBeginRendering(cb, &rendering);
	vkCmdBindPipeline(cb, VK_PIPELINE_BIND_POINT_GRAPHICS, f->pipeline);
	VkDeviceSize zero = 0;
	vkCmdBindVertexBuffers(cb, 0, 1, &f->vbo, &zero);
	vkCmdDraw(cb, 3, f->instances, 0, 0);
	vkCmdEndRendering(cb);
	for (uint32_t i = 0; i < f->count; i++) {
		barriers[i].srcStageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;
		barriers[i].srcAccessMask = VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT;
		barriers[i].dstStageMask = VK_PIPELINE_STAGE_2_HOST_BIT;
		barriers[i].dstAccessMask = VK_ACCESS_2_HOST_READ_BIT;
		barriers[i].oldLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL;
		barriers[i].newLayout = VK_IMAGE_LAYOUT_GENERAL;
	}
	vkCmdPipelineBarrier2(cb, &dep);
}

/* The points of `points` in one image of `w` by `h` with rows `pitch`
 * bytes apart: the triangle's colour `inside`, `outside` elsewhere. The
 * count of wrong points. */
static long check_points(const char *what, const uint8_t *pixels, VkDeviceSize pitch, int w,
			 int h, const uint8_t *inside, const uint8_t *outside)
{
	long wrong = 0;
	for (unsigned i = 0; i < sizeof(points) / sizeof(points[0]); i++) {
		const struct point *pt = &points[i];
		int x = (int)((pt->x + 1.0f) / 2.0f * w);
		int y = (int)((pt->y + 1.0f) / 2.0f * h);
		const uint8_t *want = pt->inside ? inside : outside;
		const uint8_t *p = &pixels[y * pitch + x * 4];
		if (!near4(p, want)) {
			wrong++;
			printf("gs3-vk: %s: (%d, %d) %s is %u %u %u %u, not %u %u %u %u\n", what, x, y,
			       pt->where, p[0], p[1], p[2], p[3], want[0], want[1], want[2], want[3]);
		}
	}
	return wrong;
}

/* The points of `points` in one RGBA32F image of `w` by `h` with rows
 * `pitch` bytes apart, each float exactly the triangle's `inside` or
 * `outside` elsewhere (GZ26b3: every value of the frame is exact in a
 * float). The count of wrong points. */
static long check_points_f32(const char *what, const uint8_t *pixels, VkDeviceSize pitch, int w,
			     int h, const float *inside, const float *outside)
{
	long wrong = 0;
	for (unsigned i = 0; i < sizeof(points) / sizeof(points[0]); i++) {
		const struct point *pt = &points[i];
		int x = (int)((pt->x + 1.0f) / 2.0f * w);
		int y = (int)((pt->y + 1.0f) / 2.0f * h);
		const float *want = pt->inside ? inside : outside;
		float p[4];
		memcpy(p, &pixels[y * pitch + x * 16], sizeof(p));
		if (memcmp(p, want, sizeof(p)) != 0) {
			wrong++;
			printf("gs3-vk: %s: (%d, %d) %s is %g %g %g %g, not %g %g %g %g\n", what, x, y,
			       pt->where, p[0], p[1], p[2], p[3], want[0], want[1], want[2], want[3]);
		}
	}
	return wrong;
}

/* `gs3-vk layers`: an RGBA8 image of three layers in optimal tiling,
 * rendered in one layered render pass of three layers: each layer cleared,
 * and the triangle drawn three times, each instance into its own layer
 * (`gl_Layer`) in a colour of that layer. The CPU reads every layer back
 * through VK_EXT_host_image_copy and checks the points of each. */
static int layered_frame(VkPhysicalDevice physical, VkDevice device, VkQueue queue, uint32_t qf)
{
	PFN_vkCopyImageToMemoryEXT copy =
		(PFN_vkCopyImageToMemoryEXT)vkGetDeviceProcAddr(device, "vkCopyImageToMemoryEXT");
	if (!copy) {
		printf("gs3-vk: layers: no vkCopyImageToMemoryEXT\n");
		return 1;
	}
	VkPhysicalDeviceMemoryProperties memory;
	vkGetPhysicalDeviceMemoryProperties(physical, &memory);
	VkImageCreateInfo image_info = {
		.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
		.imageType = VK_IMAGE_TYPE_2D,
		.format = VK_FORMAT_R8G8B8A8_UNORM,
		.extent = { LSIDE, LSIDE, 1 },
		.mipLevels = 1,
		.arrayLayers = LAYERS,
		.samples = VK_SAMPLE_COUNT_1_BIT,
		.tiling = VK_IMAGE_TILING_OPTIMAL,
		.usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_HOST_TRANSFER_BIT_EXT,
		.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED,
	};
	VkImage image;
	TRY(vkCreateImage(device, &image_info, NULL, &image), "vkCreateImage (layers)");
	VkMemoryRequirements req;
	vkGetImageMemoryRequirements(device, image, &req);
	int type = memory_type(&memory, req.memoryTypeBits, 0);
	if (type < 0) {
		printf("gs3-vk: layers: no memory for the image\n");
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
	VkImageViewCreateInfo view_info = {
		.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
		.image = image,
		.viewType = VK_IMAGE_VIEW_TYPE_2D_ARRAY,
		.format = VK_FORMAT_R8G8B8A8_UNORM,
		.subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, LAYERS },
	};
	VkImageView view;
	TRY(vkCreateImageView(device, &view_info, NULL, &view), "vkCreateImageView (layers)");
	VkBuffer vbo;
	VkDeviceMemory vbo_memory;
	if (buffer(physical, device, sizeof(vertices), VK_BUFFER_USAGE_VERTEX_BUFFER_BIT, vertices,
		   &vbo, &vbo_memory))
		return 1;
	VkShaderModule vs, fs;
	if (shader(device, gs3_vk_layer_vert, sizeof(gs3_vk_layer_vert), &vs) ||
	    shader(device, gs3_vk_layer_frag, sizeof(gs3_vk_layer_frag), &fs))
		return 1;
	VkFormat format = VK_FORMAT_R8G8B8A8_UNORM;
	VkPipelineLayout layout;
	VkPipeline pipeline;
	if (frame_pipeline(device, vs, fs, 1, &format, LSIDE, LSIDE, VK_SAMPLE_COUNT_1_BIT,
			   VK_NULL_HANDLE, &layout, &pipeline))
		return 1;
	const float clears[1][4] = { { clear_colour[0], clear_colour[1], clear_colour[2],
				       clear_colour[3] } };
	struct frame f = {
		.count = 1,
		.layers = LAYERS,
		.instances = LAYERS,
		.w = LSIDE,
		.h = LSIDE,
		.images = &image,
		.views = &view,
		.clears = clears,
		.pipeline = pipeline,
		.vbo = vbo,
	};
	if (submit_one(device, queue, qf, record_frame, &f))
		return 1;
	printf("gs3-vk: layers: the frame of %d layers is done, %llu bytes\n", LAYERS,
	       (unsigned long long)req.size);
	static uint8_t pixels[LAYERS][LSIDE * LSIDE * 4];
	VkImageToMemoryCopyEXT regions[LAYERS];
	for (int z = 0; z < LAYERS; z++)
		regions[z] = (VkImageToMemoryCopyEXT){
			.sType = VK_STRUCTURE_TYPE_IMAGE_TO_MEMORY_COPY_EXT,
			.pHostPointer = pixels[z],
			.imageSubresource = { VK_IMAGE_ASPECT_COLOR_BIT, 0, (uint32_t)z, 1 },
			.imageExtent = { LSIDE, LSIDE, 1 },
		};
	VkCopyImageToMemoryInfoEXT copy_info = {
		.sType = VK_STRUCTURE_TYPE_COPY_IMAGE_TO_MEMORY_INFO_EXT,
		.srcImage = image,
		.srcImageLayout = VK_IMAGE_LAYOUT_GENERAL,
		.regionCount = LAYERS,
		.pRegions = regions,
	};
	TRY(copy(device, &copy_info), "vkCopyImageToMemoryEXT");
	long wrong = 0;
	for (int z = 0; z < LAYERS; z++) {
		float d = 0.25f * (float)z;
		uint8_t inside[4] = { unorm(0.25f + d), unorm(1.0f - d), unorm(0.5f), 255 };
		char what[32];
		snprintf(what, sizeof(what), "layers: layer %d", z);
		wrong += check_points(what, pixels[z], LSIDE * 4, LSIDE, LSIDE, inside,
				      clear_expect);
	}
	unsigned total = LAYERS * (unsigned)(sizeof(points) / sizeof(points[0]));
	printf("gs3-vk: layers: %ld of %u points are wrong\n", wrong, total);
	if (wrong == 0)
		printf("gs3-vk: layers: each layer is cleared and has its triangle\n");
	vkDestroyPipeline(device, pipeline, NULL);
	vkDestroyPipelineLayout(device, layout, NULL);
	vkDestroyShaderModule(device, vs, NULL);
	vkDestroyShaderModule(device, fs, NULL);
	vkDestroyBuffer(device, vbo, NULL);
	vkFreeMemory(device, vbo_memory, NULL);
	vkDestroyImageView(device, view, NULL);
	vkDestroyImage(device, image, NULL);
	vkFreeMemory(device, image_memory, NULL);
	return wrong != 0;
}

/* The byte of sample `s` of pixel (x, y) of an RGBA32F image of 4 samples
 * and `w` pixels across in the GPU tiling: elements of 64 bytes, the 4
 * samples side by side, in tiles of 16 by 16 elements (16 KiB) in raster
 * order with the bits of x and y in turn inside. */
static size_t sample32_offset(int w, int x, int y, int s)
{
	int across = (w + 15) / 16;
	int tile = (y / 16) * across + x / 16;
	unsigned ix = (unsigned)(x % 16), iy = (unsigned)(y % 16), inside = 0;
	for (int bit = 0; ix || iy; bit += 2, ix >>= 1, iy >>= 1)
		inside |= (ix & 1) << bit | (iy & 1) << (bit + 1);
	return ((size_t)tile * 16 * 16 + inside) * 64 + (size_t)s * 16;
}

/* `gs3-vk eight`: eight RGBA8 images of 100 by 70 in linear tiling as the
 * eight colour attachments of one render pass, each cleared to a colour of
 * its own, and the triangle drawn once with a colour of its own into each
 * (GH14: the host's maxColorAttachments). The CPU maps each image and
 * checks its points. `eight32` (GZ26b3) makes the images RGBA32F, whose
 * last four attachments Mesa's driver spills. `blend32` (GZ26b4) is
 * `eight32` with each attachment blended, the triangle's colour added to
 * the clear, which the driver's epilog loads from a spilled attachment's
 * memory. `samples32` (GZ26b4) is `eight32` of 4 samples in optimal tiling,
 * every sample of each point checked in the image's memory. */
static int eight_frame(VkPhysicalDevice physical, VkDevice device, VkQueue queue, uint32_t qf,
		       const char *mode)
{
	const char *name = mode;
	const int wide = strcmp(mode, "eight") != 0;
	const int ms = strcmp(mode, "samples32") == 0;
	frame_blend = strcmp(mode, "blend32") == 0;
	const VkSampleCountFlagBits samples = ms ? VK_SAMPLE_COUNT_4_BIT : VK_SAMPLE_COUNT_1_BIT;
	const VkFormat format = wide ? VK_FORMAT_R32G32B32A32_SFLOAT : VK_FORMAT_R8G8B8A8_UNORM;
	VkPhysicalDeviceProperties props;
	vkGetPhysicalDeviceProperties(physical, &props);
	printf("gs3-vk: %s: maxColorAttachments %u\n", name, props.limits.maxColorAttachments);
	if (props.limits.maxColorAttachments < EIGHT) {
		printf("gs3-vk: %s: fewer than eight colour attachments\n", name);
		return 1;
	}
	VkPhysicalDeviceMemoryProperties memory;
	vkGetPhysicalDeviceMemoryProperties(physical, &memory);
	const VkMemoryPropertyFlags host =
		VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
	VkImage images[EIGHT];
	VkImageView views[EIGHT];
	VkDeviceMemory memories[EIGHT];
	VkSubresourceLayout layouts[EIGHT];
	VkFormat formats[EIGHT];
	float clears[EIGHT][4];
	for (int n = 0; n < EIGHT; n++) {
		formats[n] = format;
		clears[n][0] = 0.25f;
		clears[n][1] = (float)n / 8.0f;
		clears[n][2] = 0.75f;
		clears[n][3] = 1.0f;
		VkImageCreateInfo image_info = {
			.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
			.imageType = VK_IMAGE_TYPE_2D,
			.format = format,
			.extent = { WIDTH, HEIGHT, 1 },
			.mipLevels = 1,
			.arrayLayers = 1,
			.samples = samples,
			.tiling = ms ? VK_IMAGE_TILING_OPTIMAL : VK_IMAGE_TILING_LINEAR,
			.usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT,
			.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED,
		};
		TRY(vkCreateImage(device, &image_info, NULL, &images[n]), "vkCreateImage (eight)");
		VkMemoryRequirements req;
		vkGetImageMemoryRequirements(device, images[n], &req);
		int type = memory_type(&memory, req.memoryTypeBits, host);
		if (type < 0) {
			printf("gs3-vk: %s: no host-visible memory for an image\n", name);
			return 1;
		}
		VkMemoryAllocateInfo alloc = {
			.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
			.allocationSize = req.size,
			.memoryTypeIndex = (uint32_t)type,
		};
		TRY(vkAllocateMemory(device, &alloc, NULL, &memories[n]), "vkAllocateMemory");
		TRY(vkBindImageMemory(device, images[n], memories[n], 0), "vkBindImageMemory");
		VkImageSubresource sub = { .aspectMask = VK_IMAGE_ASPECT_COLOR_BIT };
		if (ms)
			memset(&layouts[n], 0, sizeof(layouts[n]));
		else
			vkGetImageSubresourceLayout(device, images[n], &sub, &layouts[n]);
		VkImageViewCreateInfo view_info = {
			.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
			.image = images[n],
			.viewType = VK_IMAGE_VIEW_TYPE_2D,
			.format = format,
			.subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 },
		};
		TRY(vkCreateImageView(device, &view_info, NULL, &views[n]), "vkCreateImageView");
	}
	VkBuffer vbo;
	VkDeviceMemory vbo_memory;
	if (buffer(physical, device, sizeof(vertices), VK_BUFFER_USAGE_VERTEX_BUFFER_BIT, vertices,
		   &vbo, &vbo_memory))
		return 1;
	VkShaderModule vs, fs;
	if (shader(device, gs3_vk_vert, sizeof(gs3_vk_vert), &vs) ||
	    shader(device, gs3_vk_eight_frag, sizeof(gs3_vk_eight_frag), &fs))
		return 1;
	VkPipelineLayout layout;
	VkPipeline pipeline;
	if (frame_pipeline(device, vs, fs, EIGHT, formats, WIDTH, HEIGHT, samples, VK_NULL_HANDLE,
			   &layout, &pipeline))
		return 1;
	frame_blend = 0;
	struct frame f = {
		.count = EIGHT,
		.layers = 1,
		.instances = 1,
		.w = WIDTH,
		.h = HEIGHT,
		.images = images,
		.views = views,
		.clears = (const float(*)[4])clears,
		.pipeline = pipeline,
		.vbo = vbo,
	};
	if (submit_one(device, queue, qf, record_frame, &f))
		return 1;
	printf("gs3-vk: %s: the frame of %d attachments is done\n", name, EIGHT);
	long wrong = 0;
	for (int n = 0; n < EIGHT; n++) {
		uint8_t *pixels;
		TRY(vkMapMemory(device, memories[n], 0, VK_WHOLE_SIZE, 0, (void **)&pixels),
		    "vkMapMemory");
		char what[32];
		snprintf(what, sizeof(what), "%s: attachment %d", name, n);
		if (ms) {
			float inside[4] = { (float)n / 8.0f, 1.0f - (float)n / 8.0f, 0.5f, 1.0f };
			for (unsigned i = 0; i < sizeof(points) / sizeof(points[0]); i++) {
				const struct point *pt = &points[i];
				int x = (int)((pt->x + 1.0f) / 2.0f * WIDTH);
				int y = (int)((pt->y + 1.0f) / 2.0f * HEIGHT);
				const float *want = pt->inside ? inside : clears[n];
				int bad = 0;
				for (int s = 0; s < 4; s++) {
					float p[4];
					memcpy(p, pixels + sample32_offset(WIDTH, x, y, s), sizeof(p));
					if (memcmp(p, want, sizeof(p)) != 0) {
						bad = 1;
						printf("gs3-vk: %s: (%d, %d) %s sample %d is %g %g %g %g, not %g %g %g %g\n",
						       what, x, y, pt->where, s, p[0], p[1], p[2], p[3],
						       want[0], want[1], want[2], want[3]);
					}
				}
				wrong += bad;
			}
		} else if (wide) {
			float inside[4] = { (float)n / 8.0f, 1.0f - (float)n / 8.0f, 0.5f, 1.0f };
			if (strcmp(mode, "blend32") == 0)
				for (int c = 0; c < 4; c++)
					inside[c] += clears[n][c];
			wrong += check_points_f32(what, pixels + layouts[n].offset,
						  layouts[n].rowPitch, WIDTH, HEIGHT, inside, clears[n]);
		} else {
			uint8_t inside[4] = { unorm((float)n / 8.0f), unorm(1.0f - (float)n / 8.0f),
					      unorm(0.5f), 255 };
			uint8_t outside[4] = { unorm(clears[n][0]), unorm(clears[n][1]),
					       unorm(clears[n][2]), 255 };
			wrong += check_points(what, pixels + layouts[n].offset, layouts[n].rowPitch,
					      WIDTH, HEIGHT, inside, outside);
		}
		vkUnmapMemory(device, memories[n]);
	}
	unsigned total = EIGHT * (unsigned)(sizeof(points) / sizeof(points[0]));
	printf("gs3-vk: %s: %ld of %u points are wrong\n", name, wrong, total);
	if (wrong == 0)
		printf("gs3-vk: %s: each attachment is cleared and has its triangle\n", name);
	vkDestroyPipeline(device, pipeline, NULL);
	vkDestroyPipelineLayout(device, layout, NULL);
	vkDestroyShaderModule(device, vs, NULL);
	vkDestroyShaderModule(device, fs, NULL);
	vkDestroyBuffer(device, vbo, NULL);
	vkFreeMemory(device, vbo_memory, NULL);
	for (int n = 0; n < EIGHT; n++) {
		vkDestroyImageView(device, views[n], NULL);
		vkDestroyImage(device, images[n], NULL);
		vkFreeMemory(device, memories[n], NULL);
	}
	return wrong != 0;
}

/* The frame of asahi GZ26b2c and GZ26b2d: `gs3-vk samples` and
 * `samples2`. */
#define SSIDE 64
#define SAMPLES 4
/* A pixel's 4 samples of 4 bytes, and the pixels of a 16 KiB tile. */
#define SELEMENT 16
#define STILE 32

/* The standard locations of 4 and of 2 samples in a pixel (Vulkan's), in
 * 1/16. */
static const int sample_at[SAMPLES][2] = { { 6, 2 }, { 14, 6 }, { 2, 10 }, { 10, 14 } };
static const int sample_at2[2][2] = { { 12, 12 }, { 4, 4 } };
/* The second triangle, in the top left corner, and its colour. */
static const float vertices_two[] = {
	-0.95f, -0.95f, -0.2f, -0.95f, -0.95f, -0.2f,
};
static const uint8_t two_expect[4] = { 0, 255, 64, 255 };
/* A triangle over the whole image, the draw of the read. */
static const float vertices_cover[] = { -1.0f, -1.0f, 3.0f, -1.0f, -1.0f, 3.0f };
/* What each word of the read holds before it: no colour of the frame. */
#define SUNREAD 0x01020304u

/* Which side of the edge from (ax, ay) to (bx, by) the point (x, y) is on,
 * in pixels of the image. */
static double edge(double ax, double ay, double bx, double by, double x, double y)
{
	return (bx - ax) * (y - ay) - (by - ay) * (x - ax);
}

/* Whether the triangle of `tri` covers the point (x, y) of an image of
 * SSIDE by SSIDE: 1 inside, 0 outside, -1 too near an edge to say. */
static int covers(const float *tri, double x, double y)
{
	double v[3][2];
	for (int i = 0; i < 3; i++) {
		v[i][0] = (tri[2 * i] + 1.0) / 2.0 * SSIDE;
		v[i][1] = (tri[2 * i + 1] + 1.0) / 2.0 * SSIDE;
	}
	int out = 0;
	double sign = edge(v[0][0], v[0][1], v[1][0], v[1][1], v[2][0], v[2][1]) > 0 ? 1.0 : -1.0;
	for (int i = 0; i < 3; i++) {
		const double *a = v[i], *b = v[(i + 1) % 3];
		double e = sign * edge(a[0], a[1], b[0], b[1], x, y);
		double len2 = (b[0] - a[0]) * (b[0] - a[0]) + (b[1] - a[1]) * (b[1] - a[1]);
		/* Nearer than 1/100 of a pixel. */
		if (e * e < 1e-4 * len2)
			return -1;
		if (e < 0)
			out = 1;
	}
	return !out;
}

/* The byte of sample `s` of pixel (x, y) in the GPU-tiled image of 4
 * samples. */
static size_t sample_offset(int x, int y, int s)
{
	int tile = (y / STILE) * (SSIDE / STILE) + x / STILE;
	unsigned ix = (unsigned)(x % STILE), iy = (unsigned)(y % STILE), inside = 0;
	for (int bit = 0; ix || iy; bit += 2, ix >>= 1, iy >>= 1)
		inside |= (ix & 1) << bit | (iy & 1) << (bit + 1);
	return ((size_t)tile * STILE * STILE + inside) * SELEMENT + (size_t)s * 4;
}

struct samples_pass {
	VkImage image;
	VkImageView view;
	VkPipeline tri, two, read;
	VkPipelineLayout read_layout;
	VkDescriptorSet set;
	VkBuffer vbo, vbo_two, cover, words;
};

static void record_samples(VkCommandBuffer cb, void *data)
{
	const struct samples_pass *p = data;
	VkImageMemoryBarrier2 barrier = {
		.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2,
		.srcStageMask = VK_PIPELINE_STAGE_2_TOP_OF_PIPE_BIT,
		.dstStageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
		.dstAccessMask = VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT,
		.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED,
		.newLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
		.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
		.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
		.image = p->image,
		.subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 },
	};
	VkDependencyInfo dep = {
		.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO,
		.imageMemoryBarrierCount = 1,
		.pImageMemoryBarriers = &barrier,
	};
	vkCmdPipelineBarrier2(cb, &dep);
	/* The first render pass: the clear and the triangle. */
	VkRenderingAttachmentInfo colour = {
		.sType = VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO,
		.imageView = p->view,
		.imageLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
		.loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR,
		.storeOp = VK_ATTACHMENT_STORE_OP_STORE,
	};
	memcpy(colour.clearValue.color.float32, clear_colour, sizeof(clear_colour));
	VkRenderingInfo rendering = {
		.sType = VK_STRUCTURE_TYPE_RENDERING_INFO,
		.renderArea = { { 0, 0 }, { SSIDE, SSIDE } },
		.layerCount = 1,
		.colorAttachmentCount = 1,
		.pColorAttachments = &colour,
	};
	VkDeviceSize zero = 0;
	vkCmdBeginRendering(cb, &rendering);
	vkCmdBindPipeline(cb, VK_PIPELINE_BIND_POINT_GRAPHICS, p->tri);
	vkCmdBindVertexBuffers(cb, 0, 1, &p->vbo, &zero);
	vkCmdDraw(cb, 3, 1, 0, 0);
	vkCmdEndRendering(cb);
	/* The second render pass loads the image and draws the second
	 * triangle. */
	barrier.srcStageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;
	barrier.srcAccessMask = VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT;
	barrier.dstAccessMask =
		VK_ACCESS_2_COLOR_ATTACHMENT_READ_BIT | VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT;
	barrier.oldLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL;
	vkCmdPipelineBarrier2(cb, &dep);
	colour.loadOp = VK_ATTACHMENT_LOAD_OP_LOAD;
	vkCmdBeginRendering(cb, &rendering);
	vkCmdBindPipeline(cb, VK_PIPELINE_BIND_POINT_GRAPHICS, p->two);
	vkCmdBindVertexBuffers(cb, 0, 1, &p->vbo_two, &zero);
	vkCmdDraw(cb, 3, 1, 0, 0);
	vkCmdEndRendering(cb);
	/* GZ26b2d: the third render pass loads the image and reads each
	 * sample through local read. */
	barrier.dstStageMask =
		VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT | VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
	barrier.dstAccessMask = VK_ACCESS_2_COLOR_ATTACHMENT_READ_BIT |
				VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT |
				VK_ACCESS_2_INPUT_ATTACHMENT_READ_BIT;
	barrier.newLayout = VK_IMAGE_LAYOUT_RENDERING_LOCAL_READ_KHR;
	vkCmdPipelineBarrier2(cb, &dep);
	colour.imageLayout = VK_IMAGE_LAYOUT_RENDERING_LOCAL_READ_KHR;
	vkCmdBeginRendering(cb, &rendering);
	vkCmdBindPipeline(cb, VK_PIPELINE_BIND_POINT_GRAPHICS, p->read);
	vkCmdBindDescriptorSets(cb, VK_PIPELINE_BIND_POINT_GRAPHICS, p->read_layout, 0, 1, &p->set,
				0, NULL);
	vkCmdBindVertexBuffers(cb, 0, 1, &p->cover, &zero);
	vkCmdDraw(cb, 3, 1, 0, 0);
	vkCmdEndRendering(cb);
	/* To the host: the image and the words of the read. */
	VkMemoryBarrier2 to_host = {
		.sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER_2,
		.srcStageMask = VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT,
		.srcAccessMask = VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT,
		.dstStageMask = VK_PIPELINE_STAGE_2_HOST_BIT,
		.dstAccessMask = VK_ACCESS_2_HOST_READ_BIT,
	};
	barrier.oldLayout = VK_IMAGE_LAYOUT_RENDERING_LOCAL_READ_KHR;
	barrier.srcStageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;
	barrier.srcAccessMask = VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT;
	barrier.dstStageMask = VK_PIPELINE_STAGE_2_HOST_BIT;
	barrier.dstAccessMask = VK_ACCESS_2_HOST_READ_BIT;
	barrier.newLayout = VK_IMAGE_LAYOUT_GENERAL;
	VkDependencyInfo host_dep = {
		.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO,
		.memoryBarrierCount = 1,
		.pMemoryBarriers = &to_host,
		.imageMemoryBarrierCount = 1,
		.pImageMemoryBarriers = &barrier,
	};
	vkCmdPipelineBarrier2(cb, &host_dep);
}

/* `gs3-vk samples` and `samples2`: an RGBA8 image of `count` samples,
 * cleared and given the triangle in one render pass, loaded by a second
 * that draws a second triangle, and by a third whose draw over the image,
 * run once per sample, writes every sample into a storage buffer through
 * local read (GZ26b2d). Every sample read by the shader is checked against
 * the triangles' cover of its standard location; of 4 samples the CPU also
 * reads every sample from the image's memory, the reference the shader's
 * read must equal word for word. */
static int samples_frame(VkPhysicalDevice physical, VkDevice device, VkQueue queue, uint32_t qf,
			 int count)
{
	VkPhysicalDeviceProperties props;
	vkGetPhysicalDeviceProperties(physical, &props);
	printf("gs3-vk: samples: %d samples, standardSampleLocations %u\n", count,
	       props.limits.standardSampleLocations);
	VkPhysicalDeviceMemoryProperties memory;
	vkGetPhysicalDeviceMemoryProperties(physical, &memory);
	VkSampleCountFlagBits bits = (VkSampleCountFlagBits)count;
	VkImageCreateInfo image_info = {
		.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
		.imageType = VK_IMAGE_TYPE_2D,
		.format = VK_FORMAT_R8G8B8A8_UNORM,
		.extent = { SSIDE, SSIDE, 1 },
		.mipLevels = 1,
		.arrayLayers = 1,
		.samples = bits,
		.tiling = VK_IMAGE_TILING_OPTIMAL,
		.usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_INPUT_ATTACHMENT_BIT,
		.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED,
	};
	struct samples_pass p = { 0 };
	TRY(vkCreateImage(device, &image_info, NULL, &p.image), "vkCreateImage (samples)");
	VkMemoryRequirements req;
	vkGetImageMemoryRequirements(device, p.image, &req);
	int type = memory_type(&memory, req.memoryTypeBits,
			       VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT |
				       VK_MEMORY_PROPERTY_HOST_COHERENT_BIT);
	if (type < 0 || req.size < (VkDeviceSize)SSIDE * SSIDE * 4 * count) {
		printf("gs3-vk: samples: no host-visible memory of %llu bytes for the image\n",
		       (unsigned long long)req.size);
		return 1;
	}
	VkMemoryAllocateInfo alloc = {
		.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
		.allocationSize = req.size,
		.memoryTypeIndex = (uint32_t)type,
	};
	VkDeviceMemory image_memory;
	TRY(vkAllocateMemory(device, &alloc, NULL, &image_memory), "vkAllocateMemory");
	TRY(vkBindImageMemory(device, p.image, image_memory, 0), "vkBindImageMemory");
	VkImageViewCreateInfo view_info = {
		.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
		.image = p.image,
		.viewType = VK_IMAGE_VIEW_TYPE_2D,
		.format = VK_FORMAT_R8G8B8A8_UNORM,
		.subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 },
	};
	TRY(vkCreateImageView(device, &view_info, NULL, &p.view), "vkCreateImageView (samples)");
	static uint32_t words[SSIDE * SSIDE * SAMPLES];
	for (unsigned i = 0; i < sizeof(words) / sizeof(words[0]); i++)
		words[i] = SUNREAD;
	VkDeviceMemory vbo_memory, two_memory, cover_memory, words_memory;
	if (buffer(physical, device, sizeof(vertices), VK_BUFFER_USAGE_VERTEX_BUFFER_BIT, vertices,
		   &p.vbo, &vbo_memory) ||
	    buffer(physical, device, sizeof(vertices_two), VK_BUFFER_USAGE_VERTEX_BUFFER_BIT,
		   vertices_two, &p.vbo_two, &two_memory) ||
	    buffer(physical, device, sizeof(vertices_cover), VK_BUFFER_USAGE_VERTEX_BUFFER_BIT,
		   vertices_cover, &p.cover, &cover_memory) ||
	    buffer(physical, device, sizeof(words), VK_BUFFER_USAGE_STORAGE_BUFFER_BIT, words,
		   &p.words, &words_memory))
		return 1;
	VkDescriptorSetLayoutBinding bindings[2] = {
		{ 0, VK_DESCRIPTOR_TYPE_INPUT_ATTACHMENT, 1, VK_SHADER_STAGE_FRAGMENT_BIT, NULL },
		{ 1, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1, VK_SHADER_STAGE_FRAGMENT_BIT, NULL },
	};
	VkDescriptorSetLayoutCreateInfo set_info = {
		.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
		.bindingCount = 2,
		.pBindings = bindings,
	};
	VkDescriptorSetLayout set_layout;
	TRY(vkCreateDescriptorSetLayout(device, &set_info, NULL, &set_layout),
	    "vkCreateDescriptorSetLayout");
	VkDescriptorPoolSize sizes[2] = {
		{ VK_DESCRIPTOR_TYPE_INPUT_ATTACHMENT, 1 },
		{ VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1 },
	};
	VkDescriptorPoolCreateInfo pool_info = {
		.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO,
		.maxSets = 1,
		.poolSizeCount = 2,
		.pPoolSizes = sizes,
	};
	VkDescriptorPool pool;
	TRY(vkCreateDescriptorPool(device, &pool_info, NULL, &pool), "vkCreateDescriptorPool");
	VkDescriptorSetAllocateInfo set_alloc = {
		.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
		.descriptorPool = pool,
		.descriptorSetCount = 1,
		.pSetLayouts = &set_layout,
	};
	TRY(vkAllocateDescriptorSets(device, &set_alloc, &p.set), "vkAllocateDescriptorSets");
	VkDescriptorImageInfo input = {
		.imageView = p.view,
		.imageLayout = VK_IMAGE_LAYOUT_RENDERING_LOCAL_READ_KHR,
	};
	VkDescriptorBufferInfo out = { p.words, 0, VK_WHOLE_SIZE };
	VkWriteDescriptorSet writes[2] = {
		{ .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, .dstSet = p.set, .dstBinding = 0,
		  .descriptorCount = 1, .descriptorType = VK_DESCRIPTOR_TYPE_INPUT_ATTACHMENT,
		  .pImageInfo = &input },
		{ .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, .dstSet = p.set, .dstBinding = 1,
		  .descriptorCount = 1, .descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
		  .pBufferInfo = &out },
	};
	vkUpdateDescriptorSets(device, 2, writes, 0, NULL);
	VkShaderModule vs, tri_fs, two_fs, read_fs;
	if (shader(device, gs3_vk_vert, sizeof(gs3_vk_vert), &vs) ||
	    shader(device, gs3_vk_samples_tri_frag, sizeof(gs3_vk_samples_tri_frag), &tri_fs) ||
	    shader(device, gs3_vk_samples_two_frag, sizeof(gs3_vk_samples_two_frag), &two_fs) ||
	    shader(device, gs3_vk_samples_frag, sizeof(gs3_vk_samples_frag), &read_fs))
		return 1;
	VkFormat format = VK_FORMAT_R8G8B8A8_UNORM;
	VkPipelineLayout tri_layout, two_layout;
	if (frame_pipeline(device, vs, tri_fs, 1, &format, SSIDE, SSIDE, bits, VK_NULL_HANDLE,
			   &tri_layout, &p.tri) ||
	    frame_pipeline(device, vs, two_fs, 1, &format, SSIDE, SSIDE, bits, VK_NULL_HANDLE,
			   &two_layout, &p.two) ||
	    frame_pipeline(device, vs, read_fs, 1, &format, SSIDE, SSIDE, bits, set_layout,
			   &p.read_layout, &p.read))
		return 1;
	if (submit_one(device, queue, qf, record_samples, &p))
		return 1;
	printf("gs3-vk: samples: the frame of %d samples is done, %llu bytes\n", count,
	       (unsigned long long)req.size);
	const uint8_t *bytes = NULL;
	if (count == SAMPLES)
		TRY(vkMapMemory(device, image_memory, 0, VK_WHOLE_SIZE, 0, (void **)&bytes),
		    "vkMapMemory");
	const uint32_t *read;
	TRY(vkMapMemory(device, words_memory, 0, VK_WHOLE_SIZE, 0, (void **)&read),
	    "vkMapMemory (words)");
	long wrong = 0, near = 0, mixed = 0, inside = 0, second = 0, unread = 0, differ = 0;
	for (int y = 0; y < SSIDE; y++)
		for (int x = 0; x < SSIDE; x++) {
			int seen[2] = { 0, 0 };
			for (int s = 0; s < count; s++) {
				const int *at = count == SAMPLES ? sample_at[s] : sample_at2[s];
				double sx = x + at[0] / 16.0, sy = y + at[1] / 16.0;
				int c2 = covers(vertices_two, sx, sy), c1 = covers(vertices, sx, sy);
				uint32_t w = read[(y * SSIDE + x) * SAMPLES + s];
				uint8_t got[4] = { w & 0xff, (w >> 8) & 0xff, (w >> 16) & 0xff, w >> 24 };
				unread += w == SUNREAD;
				/* The CPU's read of 4 samples, the reference. */
				if (bytes && memcmp(got, bytes + sample_offset(x, y, s), 4) != 0) {
					if (differ < 16) {
						const uint8_t *c = bytes + sample_offset(x, y, s);
						printf("gs3-vk: samples: (%d, %d) sample %d is %u %u %u %u by the shader, %u %u %u %u in memory\n",
						       x, y, s, got[0], got[1], got[2], got[3], c[0], c[1],
						       c[2], c[3]);
					}
					differ++;
				}
				if (c2 < 0 || (c2 == 0 && c1 < 0)) {
					near++;
					continue;
				}
				const uint8_t *want = c2	? two_expect
						      : c1 ? tri_expect
							   : clear_expect;
				second += c2;
				seen[c1 && !c2]++;
				if (!near4(got, want)) {
					if (wrong < 16)
						printf("gs3-vk: samples: (%d, %d) sample %d is %u %u %u %u, not %u %u %u %u\n",
						       x, y, s, got[0], got[1], got[2], got[3], want[0],
						       want[1], want[2], want[3]);
					wrong++;
				}
			}
			mixed += seen[0] && seen[1];
			inside += seen[1] == count;
		}
	if (bytes)
		vkUnmapMemory(device, image_memory);
	vkUnmapMemory(device, words_memory);
	unsigned total = SSIDE * SSIDE * count;
	printf("gs3-vk: samples: %ld of %u samples are wrong, %ld on an edge, %ld unread\n", wrong,
	       total, near, unread);
	printf("gs3-vk: samples: %ld pixels inside, %ld pixels of both colours, %ld samples of the second triangle\n",
	       inside, mixed, second);
	if (bytes)
		printf("gs3-vk: samples: %ld samples of the shader's read differ from the memory's\n",
		       differ);
	int ok = wrong == 0 && unread == 0 && differ == 0 && mixed > 0 && inside > 0 && second > 0;
	if (ok)
		printf("gs3-vk: samples: every sample is read back as its location's cover\n");
	vkDestroyPipeline(device, p.tri, NULL);
	vkDestroyPipeline(device, p.two, NULL);
	vkDestroyPipeline(device, p.read, NULL);
	vkDestroyPipelineLayout(device, tri_layout, NULL);
	vkDestroyPipelineLayout(device, two_layout, NULL);
	vkDestroyPipelineLayout(device, p.read_layout, NULL);
	vkDestroyDescriptorPool(device, pool, NULL);
	vkDestroyDescriptorSetLayout(device, set_layout, NULL);
	vkDestroyShaderModule(device, vs, NULL);
	vkDestroyShaderModule(device, tri_fs, NULL);
	vkDestroyShaderModule(device, two_fs, NULL);
	vkDestroyShaderModule(device, read_fs, NULL);
	vkDestroyBuffer(device, p.vbo, NULL);
	vkDestroyBuffer(device, p.vbo_two, NULL);
	vkDestroyBuffer(device, p.cover, NULL);
	vkDestroyBuffer(device, p.words, NULL);
	vkFreeMemory(device, vbo_memory, NULL);
	vkFreeMemory(device, two_memory, NULL);
	vkFreeMemory(device, cover_memory, NULL);
	vkFreeMemory(device, words_memory, NULL);
	vkDestroyImageView(device, p.view, NULL);
	vkDestroyImage(device, p.image, NULL);
	vkFreeMemory(device, image_memory, NULL);
	return !ok;
}

/* The textured frame of `gs3-vk tex` (GZ23). */
#define TEX 16
#define LEVELS 3
#define SIDE 64

static const float border_colour[4] = { 0.2f, 0.9f, 0.4f, 1.0f };
static const uint8_t border_expect[4] = { 51, 230, 102, 255 };

/* The texel (i, j) of a level: level 0 and level 2 give each texel a
 * colour of its own, level 1 is grey, so a texel read from the wrong place
 * or the wrong level is a wrong colour. */
static void texel(int level, int i, int j, uint8_t out[4])
{
	switch (level) {
	case 0:
		out[0] = (uint8_t)(i * 16);
		out[1] = (uint8_t)(j * 16);
		out[2] = 128;
		break;
	case 1:
		out[0] = out[1] = out[2] = 128;
		break;
	default:
		out[0] = 255;
		out[1] = (uint8_t)(i * 64);
		out[2] = (uint8_t)(j * 64);
		break;
	}
	out[3] = 255;
}

/* What the fragment shader gives at pixel (x, y), and which of the three
 * it is: 0 a texel of level 0, 2 a texel of level 2, 3 the border. No
 * pixel centre falls on a texel's edge or on the border's. */
static int expect(int x, int y, uint8_t out[4])
{
	float u = ((float)x + 0.5f) / SIDE, v = ((float)y + 0.5f) / SIDE;
	if (u < 0.5f) {
		texel(0, (int)(u * 2.0f * TEX), (int)(v * TEX), out);
		return 0;
	}
	float s = (u - 0.5f) * 3.0f - 0.25f;
	if (s < 0.0f || s >= 1.0f) {
		memcpy(out, border_expect, 4);
		return 3;
	}
	texel(2, (int)(s * (TEX >> 2)), (int)(v * (TEX >> 2)), out);
	return 2;
}

/* The picked frame of `gs3-vk pick` (GZ24): 64 layers of 4 by 4, each one
 * colour, and the element each 8 by 8 block of the image picks in round
 * `round`, with high bits that the shader's `& 63` drops. */
#define PICKS 64
#define PICK_TEX 4

static void pick_colour(int layer, uint8_t out[4])
{
	out[0] = (uint8_t)(layer * 4);
	out[1] = (uint8_t)(255 - layer * 4);
	out[2] = (uint8_t)(layer * 37);
	out[3] = (uint8_t)(255 - layer);
}

static uint32_t pick_value(int block, int round)
{
	return (uint32_t)((block * 37 + 5 + 11 * round) % 48 + 64 * (block % 3));
}

static int buffer(VkPhysicalDevice physical, VkDevice device, VkDeviceSize size,
		  VkBufferUsageFlags usage, const void *data, VkBuffer *out, VkDeviceMemory *mem)
{
	VkPhysicalDeviceMemoryProperties memory;
	vkGetPhysicalDeviceMemoryProperties(physical, &memory);
	VkBufferCreateInfo info = {
		.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,
		.size = size,
		.usage = usage,
	};
	TRY(vkCreateBuffer(device, &info, NULL, out), "vkCreateBuffer");
	VkMemoryRequirements req;
	vkGetBufferMemoryRequirements(device, *out, &req);
	int type = memory_type(&memory, req.memoryTypeBits,
			       VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT |
				       VK_MEMORY_PROPERTY_HOST_COHERENT_BIT);
	if (type < 0) {
		printf("gs3-vk: tex: no host-visible memory for a buffer\n");
		return 1;
	}
	VkMemoryAllocateInfo alloc = {
		.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
		.allocationSize = req.size,
		.memoryTypeIndex = (uint32_t)type,
	};
	TRY(vkAllocateMemory(device, &alloc, NULL, mem), "vkAllocateMemory");
	TRY(vkBindBufferMemory(device, *out, *mem, 0), "vkBindBufferMemory");
	void *mapped;
	TRY(vkMapMemory(device, *mem, 0, VK_WHOLE_SIZE, 0, &mapped), "vkMapMemory");
	memcpy(mapped, data, (size_t)size);
	vkUnmapMemory(device, *mem);
	return 0;
}

static int textured(VkPhysicalDevice physical, VkDevice device, VkQueue queue, uint32_t qf,
		    int pick)
{
	const char *what = pick ? "pick" : "tex";
	const uint32_t side = pick ? PICK_TEX : TEX, levels_n = pick ? 1 : LEVELS;
	const uint32_t layers = pick ? PICKS : 1;
	VkPhysicalDeviceMemoryProperties memory;
	vkGetPhysicalDeviceMemoryProperties(physical, &memory);
	const VkMemoryPropertyFlags host =
		VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
	PFN_vkTransitionImageLayoutEXT transition =
		(PFN_vkTransitionImageLayoutEXT)vkGetDeviceProcAddr(device, "vkTransitionImageLayoutEXT");
	PFN_vkCopyMemoryToImageEXT copy =
		(PFN_vkCopyMemoryToImageEXT)vkGetDeviceProcAddr(device, "vkCopyMemoryToImageEXT");
	if (!transition || !copy) {
		printf("gs3-vk: tex: no entry points of VK_EXT_host_image_copy\n");
		return 1;
	}

	/* The texture, optimal tiling, three levels, written by the CPU. */
	VkImageCreateInfo tex_info = {
		.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
		.imageType = VK_IMAGE_TYPE_2D,
		.format = VK_FORMAT_R8G8B8A8_UNORM,
		.extent = { side, side, 1 },
		.mipLevels = levels_n,
		.arrayLayers = layers,
		.samples = VK_SAMPLE_COUNT_1_BIT,
		.tiling = VK_IMAGE_TILING_OPTIMAL,
		.usage = VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_HOST_TRANSFER_BIT_EXT,
		.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED,
	};
	VkImage texture;
	TRY(vkCreateImage(device, &tex_info, NULL, &texture), "vkCreateImage (texture)");
	VkMemoryRequirements req;
	vkGetImageMemoryRequirements(device, texture, &req);
	int type = memory_type(&memory, req.memoryTypeBits, host);
	if (type < 0)
		type = memory_type(&memory, req.memoryTypeBits, 0);
	if (type < 0) {
		printf("gs3-vk: tex: no memory for the texture\n");
		return 1;
	}
	VkMemoryAllocateInfo alloc = {
		.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
		.allocationSize = req.size,
		.memoryTypeIndex = (uint32_t)type,
	};
	VkDeviceMemory texture_memory;
	TRY(vkAllocateMemory(device, &alloc, NULL, &texture_memory), "vkAllocateMemory (texture)");
	TRY(vkBindImageMemory(device, texture, texture_memory, 0), "vkBindImageMemory (texture)");
	VkHostImageLayoutTransitionInfoEXT to_general = {
		.sType = VK_STRUCTURE_TYPE_HOST_IMAGE_LAYOUT_TRANSITION_INFO_EXT,
		.image = texture,
		.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED,
		.newLayout = VK_IMAGE_LAYOUT_GENERAL,
		.subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, levels_n, 0, layers },
	};
	TRY(transition(device, 1, &to_general), "vkTransitionImageLayoutEXT");
	static uint8_t levels[LEVELS][TEX * TEX * 4];
	static uint8_t picked[PICKS][PICK_TEX * PICK_TEX * 4];
	VkMemoryToImageCopyEXT regions[PICKS];
	for (int l = 0; pick && l < PICKS; l++) {
		for (int t = 0; t < PICK_TEX * PICK_TEX; t++)
			pick_colour(l, &picked[l][t * 4]);
		regions[l] = (VkMemoryToImageCopyEXT){
			.sType = VK_STRUCTURE_TYPE_MEMORY_TO_IMAGE_COPY_EXT,
			.pHostPointer = picked[l],
			.imageSubresource = { VK_IMAGE_ASPECT_COLOR_BIT, 0, (uint32_t)l, 1 },
			.imageExtent = { PICK_TEX, PICK_TEX, 1 },
		};
	}
	for (int l = 0; !pick && l < LEVELS; l++) {
		int side = TEX >> l;
		for (int j = 0; j < side; j++)
			for (int i = 0; i < side; i++)
				texel(l, i, j, &levels[l][(j * side + i) * 4]);
		regions[l] = (VkMemoryToImageCopyEXT){
			.sType = VK_STRUCTURE_TYPE_MEMORY_TO_IMAGE_COPY_EXT,
			.pHostPointer = levels[l],
			.imageSubresource = { VK_IMAGE_ASPECT_COLOR_BIT, (uint32_t)l, 0, 1 },
			.imageExtent = { (uint32_t)side, (uint32_t)side, 1 },
		};
	}
	VkCopyMemoryToImageInfoEXT copy_info = {
		.sType = VK_STRUCTURE_TYPE_COPY_MEMORY_TO_IMAGE_INFO_EXT,
		.dstImage = texture,
		.dstImageLayout = VK_IMAGE_LAYOUT_GENERAL,
		.regionCount = pick ? PICKS : LEVELS,
		.pRegions = regions,
	};
	TRY(copy(device, &copy_info), "vkCopyMemoryToImageEXT");
	if (pick)
		printf("gs3-vk: pick: %d layers written by the host, %llu bytes\n", PICKS,
		       (unsigned long long)req.size);
	else
		printf("gs3-vk: tex: %d levels written by the host, %llu bytes\n", LEVELS,
		       (unsigned long long)req.size);
	/* One view for the textured frame, one for each layer for the
	 * picked one. */
	VkImageView views[PICKS];
	for (uint32_t l = 0; l < layers; l++) {
		VkImageViewCreateInfo tex_view_info = {
			.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
			.image = texture,
			.viewType = VK_IMAGE_VIEW_TYPE_2D,
			.format = VK_FORMAT_R8G8B8A8_UNORM,
			.subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, levels_n, l, 1 },
		};
		TRY(vkCreateImageView(device, &tex_view_info, NULL, &views[l]),
		    "vkCreateImageView (texture)");
	}
	VkImageView texture_view = views[0];

	/* The two samplers. */
	VkSamplerCreateInfo near_info = {
		.sType = VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO,
		.magFilter = VK_FILTER_NEAREST,
		.minFilter = VK_FILTER_NEAREST,
		.mipmapMode = VK_SAMPLER_MIPMAP_MODE_NEAREST,
		.addressModeU = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
		.addressModeV = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
		.addressModeW = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
		.minLod = 0.0f,
		.maxLod = 0.0f,
	};
	VkSampler near;
	TRY(vkCreateSampler(device, &near_info, NULL, &near), "vkCreateSampler (nearest)");
	VkSamplerCustomBorderColorCreateInfoEXT custom = {
		.sType = VK_STRUCTURE_TYPE_SAMPLER_CUSTOM_BORDER_COLOR_CREATE_INFO_EXT,
		.format = VK_FORMAT_R8G8B8A8_UNORM,
	};
	memcpy(custom.customBorderColor.float32, border_colour, sizeof(border_colour));
	VkSamplerCreateInfo border_info = near_info;
	border_info.pNext = &custom;
	border_info.addressModeU = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_BORDER;
	border_info.addressModeV = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_BORDER;
	border_info.addressModeW = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_BORDER;
	border_info.borderColor = VK_BORDER_COLOR_FLOAT_CUSTOM_EXT;
	border_info.maxLod = VK_LOD_CLAMP_NONE;
	VkSampler bordered;
	TRY(vkCreateSampler(device, &border_info, NULL, &bordered), "vkCreateSampler (border)");

	/* The descriptor set: the texture and the two samplers. */
	VkDescriptorSetLayoutBinding set_bindings[3] = {
		{ 0, VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE, 1, VK_SHADER_STAGE_FRAGMENT_BIT, NULL },
		{ 1, VK_DESCRIPTOR_TYPE_SAMPLER, 1, VK_SHADER_STAGE_FRAGMENT_BIT, NULL },
		{ 2, VK_DESCRIPTOR_TYPE_SAMPLER, 1, VK_SHADER_STAGE_FRAGMENT_BIT, NULL },
	};
	/* The picked frame's: 64 combined image samplers at binding 4 and the
	 * storage buffer of the picks at binding 5, as `gs3-vk-pick.frag`. */
	VkDescriptorSetLayoutBinding pick_bindings[2] = {
		{ 4, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, PICKS, VK_SHADER_STAGE_FRAGMENT_BIT,
		  NULL },
		{ 5, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1, VK_SHADER_STAGE_FRAGMENT_BIT, NULL },
	};
	VkDescriptorSetLayoutCreateInfo set_layout_info = {
		.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
		.bindingCount = pick ? 2 : 3,
		.pBindings = pick ? pick_bindings : set_bindings,
	};
	VkDescriptorSetLayout set_layout;
	TRY(vkCreateDescriptorSetLayout(device, &set_layout_info, NULL, &set_layout),
	    "vkCreateDescriptorSetLayout");
	VkDescriptorPoolSize sizes[2] = {
		{ VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE, 1 },
		{ VK_DESCRIPTOR_TYPE_SAMPLER, 2 },
	};
	VkDescriptorPoolSize pick_sizes[2] = {
		{ VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, PICKS },
		{ VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1 },
	};
	VkDescriptorPoolCreateInfo pool_info = {
		.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO,
		.maxSets = 1,
		.poolSizeCount = 2,
		.pPoolSizes = pick ? pick_sizes : sizes,
	};
	VkDescriptorPool descriptor_pool;
	TRY(vkCreateDescriptorPool(device, &pool_info, NULL, &descriptor_pool),
	    "vkCreateDescriptorPool");
	VkDescriptorSetAllocateInfo set_alloc = {
		.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
		.descriptorPool = descriptor_pool,
		.descriptorSetCount = 1,
		.pSetLayouts = &set_layout,
	};
	VkDescriptorSet set;
	TRY(vkAllocateDescriptorSets(device, &set_alloc, &set), "vkAllocateDescriptorSets");
	VkDescriptorImageInfo image_desc = { VK_NULL_HANDLE, texture_view, VK_IMAGE_LAYOUT_GENERAL };
	VkDescriptorImageInfo near_desc = { near, VK_NULL_HANDLE, VK_IMAGE_LAYOUT_UNDEFINED };
	VkDescriptorImageInfo border_desc = { bordered, VK_NULL_HANDLE, VK_IMAGE_LAYOUT_UNDEFINED };
	VkWriteDescriptorSet writes[3] = {
		{ .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, .dstSet = set, .dstBinding = 0,
		  .descriptorCount = 1, .descriptorType = VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE,
		  .pImageInfo = &image_desc },
		{ .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, .dstSet = set, .dstBinding = 1,
		  .descriptorCount = 1, .descriptorType = VK_DESCRIPTOR_TYPE_SAMPLER,
		  .pImageInfo = &near_desc },
		{ .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, .dstSet = set, .dstBinding = 2,
		  .descriptorCount = 1, .descriptorType = VK_DESCRIPTOR_TYPE_SAMPLER,
		  .pImageInfo = &border_desc },
	};
	/* The picks: 64 words, one for each block, and the buffer the CPU
	 * changes between the two rounds. */
	uint32_t picks[PICKS];
	for (int b = 0; b < PICKS; b++)
		picks[b] = pick_value(b, 0);
	VkBuffer pick_buffer = VK_NULL_HANDLE;
	VkDeviceMemory pick_memory = VK_NULL_HANDLE;
	if (pick) {
		if (buffer(physical, device, sizeof(picks), VK_BUFFER_USAGE_STORAGE_BUFFER_BIT, picks,
			   &pick_buffer, &pick_memory))
			return 1;
		VkDescriptorImageInfo elements[PICKS];
		for (int l = 0; l < PICKS; l++)
			elements[l] = (VkDescriptorImageInfo){ near, views[l], VK_IMAGE_LAYOUT_GENERAL };
		VkDescriptorBufferInfo pick_desc = { pick_buffer, 0, VK_WHOLE_SIZE };
		VkWriteDescriptorSet pick_writes[2] = {
			{ .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, .dstSet = set,
			  .dstBinding = 4, .descriptorCount = PICKS,
			  .descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
			  .pImageInfo = elements },
			{ .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, .dstSet = set,
			  .dstBinding = 5, .descriptorCount = 1,
			  .descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
			  .pBufferInfo = &pick_desc },
		};
		vkUpdateDescriptorSets(device, 2, pick_writes, 0, NULL);
	} else {
		vkUpdateDescriptorSets(device, 3, writes, 0, NULL);
	}

	/* The target, linear, in memory the CPU maps (F4 of GZ22). */
	VkImageCreateInfo image_info = {
		.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
		.imageType = VK_IMAGE_TYPE_2D,
		.format = VK_FORMAT_R8G8B8A8_UNORM,
		.extent = { SIDE, SIDE, 1 },
		.mipLevels = 1,
		.arrayLayers = 1,
		.samples = VK_SAMPLE_COUNT_1_BIT,
		.tiling = VK_IMAGE_TILING_LINEAR,
		.usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT,
		.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED,
	};
	VkImage image;
	TRY(vkCreateImage(device, &image_info, NULL, &image), "vkCreateImage");
	vkGetImageMemoryRequirements(device, image, &req);
	type = memory_type(&memory, req.memoryTypeBits, host);
	if (type < 0) {
		printf("gs3-vk: tex: no host-visible memory for the image\n");
		return 1;
	}
	alloc.allocationSize = req.size;
	alloc.memoryTypeIndex = (uint32_t)type;
	VkDeviceMemory image_memory;
	TRY(vkAllocateMemory(device, &alloc, NULL, &image_memory), "vkAllocateMemory");
	TRY(vkBindImageMemory(device, image, image_memory, 0), "vkBindImageMemory");
	VkImageSubresource sub = { .aspectMask = VK_IMAGE_ASPECT_COLOR_BIT };
	VkSubresourceLayout layout;
	vkGetImageSubresourceLayout(device, image, &sub, &layout);
	VkImageViewCreateInfo view_info = {
		.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
		.image = image,
		.viewType = VK_IMAGE_VIEW_TYPE_2D,
		.format = VK_FORMAT_R8G8B8A8_UNORM,
		.subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 },
	};
	VkImageView view;
	TRY(vkCreateImageView(device, &view_info, NULL, &view), "vkCreateImageView");

	/* Two triangles over the whole image. */
	static const float quad[] = {
		-1.0f, -1.0f, 1.0f, -1.0f, -1.0f, 1.0f, 1.0f, -1.0f, 1.0f, 1.0f, -1.0f, 1.0f,
	};
	VkBuffer vbo;
	VkDeviceMemory vbo_memory;
	if (buffer(physical, device, sizeof(quad), VK_BUFFER_USAGE_VERTEX_BUFFER_BIT, quad, &vbo,
		   &vbo_memory))
		return 1;

	/* The pipeline. */
	VkShaderModule vs, fs;
	if (shader(device, gs3_vk_vert, sizeof(gs3_vk_vert), &vs) ||
	    (pick ? shader(device, gs3_vk_pick_frag, sizeof(gs3_vk_pick_frag), &fs)
		  : shader(device, gs3_vk_tex_frag, sizeof(gs3_vk_tex_frag), &fs)))
		return 1;
	VkPipelineLayoutCreateInfo layout_info = {
		.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
		.setLayoutCount = 1,
		.pSetLayouts = &set_layout,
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
	VkViewport viewport = { 0, 0, SIDE, SIDE, 0, 1 };
	VkRect2D scissor = { { 0, 0 }, { SIDE, SIDE } };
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

	/* The commands. */
	VkCommandPoolCreateInfo cpool_info = {
		.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
		.queueFamilyIndex = qf,
	};
	VkCommandPool pool;
	TRY(vkCreateCommandPool(device, &cpool_info, NULL, &pool), "vkCreateCommandPool");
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
		.flags = pick ? 0 : VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT,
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
	vkCmdBindDescriptorSets(cb, VK_PIPELINE_BIND_POINT_GRAPHICS, pipeline_layout, 0, 1, &set, 0,
				NULL);
	VkDeviceSize zero = 0;
	vkCmdBindVertexBuffers(cb, 0, 1, &vbo, &zero);
	vkCmdDraw(cb, 6, 1, 0, 0);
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
	long wrong = 0;
	for (int round = 0; round < (pick ? 2 : 1); round++) {
		if (round) {
			/* The second round: other picks, the same commands. */
			for (int b = 0; b < PICKS; b++)
				picks[b] = pick_value(b, round);
			void *mapped;
			TRY(vkMapMemory(device, pick_memory, 0, VK_WHOLE_SIZE, 0, &mapped), "vkMapMemory");
			memcpy(mapped, picks, sizeof(picks));
			vkUnmapMemory(device, pick_memory);
			TRY(vkResetFences(device, 1, &fence), "vkResetFences");
		}
		struct timespec t0, t1;
		clock_gettime(CLOCK_MONOTONIC, &t0);
		TRY(vkQueueSubmit(queue, 1, &submit, fence), "vkQueueSubmit");
		TRY(vkWaitForFences(device, 1, &fence, VK_TRUE, UINT64_MAX), "vkWaitForFences");
		clock_gettime(CLOCK_MONOTONIC, &t1);
		double ms = (double)(t1.tv_sec - t0.tv_sec) * 1e3 + (double)(t1.tv_nsec - t0.tv_nsec) / 1e6;
		if (pick)
			printf("gs3-vk: pick: frame %d is done\n", round);
		else
			printf("gs3-vk: tex: the frame is done\n");
		/* The time of the frame, submit to fence, as the guest sees it. */
		printf("gs3-vk: %s: frame %d took %.3f ms\n", what, round, ms);

		/* The read-back of every pixel. */
		uint8_t *pixels;
		TRY(vkMapMemory(device, image_memory, 0, VK_WHOLE_SIZE, 0, (void **)&pixels),
		    "vkMapMemory");
		pixels += layout.offset;
		long kinds[4] = { 0, 0, 0, 0 }, frame_wrong = 0, layers_seen[PICKS] = { 0 };
		for (int y = 0; y < SIDE; y++)
			for (int x = 0; x < SIDE; x++) {
				uint8_t want[4];
				int kind = 0;
				if (pick) {
					int layer = (int)(picks[(y / 8) * 8 + x / 8] & 63);
					pick_colour(layer, want);
					layers_seen[layer] = 1;
				} else {
					kind = expect(x, y, want);
				}
				const uint8_t *p = &pixels[y * layout.rowPitch + x * 4];
				int same = 1;
				for (int c = 0; c < 4; c++)
					same &= abs((int)p[c] - (int)want[c]) <= 1;
				if (same) {
					kinds[kind]++;
					continue;
				}
				if (frame_wrong < 12)
					printf("gs3-vk: %s: (%d, %d) is %u %u %u %u, not %u %u %u %u\n", what, x,
					       y, p[0], p[1], p[2], p[3], want[0], want[1], want[2], want[3]);
				frame_wrong++;
			}
		wrong += frame_wrong;
		if (pick) {
			int distinct = 0;
			for (int l = 0; l < PICKS; l++)
				distinct += layers_seen[l] != 0;
			printf("gs3-vk: pick: frame %d: %ld of %d pixels are wrong, %d distinct textures picked\n",
			       round, frame_wrong, SIDE * SIDE, distinct);
		} else {
			printf("gs3-vk: tex: %ld of %d pixels are wrong: %ld are texels of level 0, %ld of level 2, %ld the border colour\n",
			       frame_wrong, SIDE * SIDE, kinds[0], kinds[2], kinds[3]);
		}
		vkUnmapMemory(device, image_memory);
	}
	if (wrong == 0)
		printf(pick ? "gs3-vk: pick: the picked quad is drawn\n"
			    : "gs3-vk: tex: the textured quad is drawn\n");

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
	vkDestroyDescriptorPool(device, descriptor_pool, NULL);
	vkDestroyDescriptorSetLayout(device, set_layout, NULL);
	vkDestroySampler(device, near, NULL);
	vkDestroySampler(device, bordered, NULL);
	for (uint32_t l = 0; l < layers; l++)
		vkDestroyImageView(device, views[l], NULL);
	if (pick) {
		vkDestroyBuffer(device, pick_buffer, NULL);
		vkFreeMemory(device, pick_memory, NULL);
	}
	vkDestroyImage(device, texture, NULL);
	vkFreeMemory(device, texture_memory, NULL);
	return wrong != 0;
}

/* The sparse frames of `gs3-vk sparse` (GZ27c). */
#define SPARSE_SIDE 256
#define SPARSE_BLOCKS 4

static const float sparse_salt[2] = { 0.25f, 0.75f };
static const uint8_t sparse_salt_expect[2] = { 64, 191 };

/* A graphics pipeline of the vertex shader of gs3-vk and `frag` over a
 * frame of `width` by `height` into one RGBA8 attachment. */
static int sparse_pipeline(VkDevice device, VkShaderModule vs, VkShaderModule fs,
			   VkPipelineLayout layout, uint32_t width, uint32_t height,
			   VkPipeline *out)
{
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
	VkViewport viewport = { 0, 0, (float)width, (float)height, 0, 1 };
	VkRect2D scissor = { { 0, 0 }, { width, height } };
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
	VkGraphicsPipelineCreateInfo info = {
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
		.layout = layout,
	};
	TRY(vkCreateGraphicsPipelines(device, VK_NULL_HANDLE, 1, &info, NULL, out),
	    "vkCreateGraphicsPipelines (sparse)");
	return 0;
}

/* A layout transition of the colour of `image` between two stages. */
static void sparse_barrier(VkCommandBuffer cb, VkImage image, VkImageLayout from,
			   VkImageLayout to, VkPipelineStageFlags2 src, VkAccessFlags2 src_access,
			   VkPipelineStageFlags2 dst, VkAccessFlags2 dst_access)
{
	VkImageMemoryBarrier2 barrier = {
		.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2,
		.srcStageMask = src,
		.srcAccessMask = src_access,
		.dstStageMask = dst,
		.dstAccessMask = dst_access,
		.oldLayout = from,
		.newLayout = to,
		.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
		.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
		.image = image,
		.subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 },
	};
	VkDependencyInfo dep = {
		.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO,
		.imageMemoryBarrierCount = 1,
		.pImageMemoryBarriers = &barrier,
	};
	vkCmdPipelineBarrier2(cb, &dep);
}

/* One render pass of one draw of six vertices into `view`. */
static void sparse_draw(VkCommandBuffer cb, VkImageView view, VkPipeline pipeline, VkBuffer vbo)
{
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
		.renderArea = { { 0, 0 }, { SPARSE_SIDE, SPARSE_SIDE } },
		.layerCount = 1,
		.colorAttachmentCount = 1,
		.pColorAttachments = &colour,
	};
	vkCmdBeginRendering(cb, &rendering);
	vkCmdBindPipeline(cb, VK_PIPELINE_BIND_POINT_GRAPHICS, pipeline);
	VkDeviceSize zero = 0;
	vkCmdBindVertexBuffers(cb, 0, 1, &vbo, &zero);
	vkCmdDraw(cb, 6, 1, 0, 0);
	vkCmdEndRendering(cb);
}

/* Submits `cb` and waits for it. */
static int sparse_submit(VkDevice device, VkQueue queue, VkCommandBuffer cb, VkFence fence)
{
	VkSubmitInfo submit = {
		.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO,
		.commandBufferCount = 1,
		.pCommandBuffers = &cb,
	};
	TRY(vkResetFences(device, 1, &fence), "vkResetFences");
	TRY(vkQueueSubmit(queue, 1, &submit, fence), "vkQueueSubmit");
	TRY(vkWaitForFences(device, 1, &fence, VK_TRUE, UINT64_MAX), "vkWaitForFences");
	return 0;
}

/* Binds what `info` names and waits for the bind. */
static int sparse_bind(VkDevice device, VkQueue queue, const VkBindSparseInfo *info, VkFence fence)
{
	TRY(vkResetFences(device, 1, &fence), "vkResetFences");
	TRY(vkQueueBindSparse(queue, 1, info, fence), "vkQueueBindSparse");
	TRY(vkWaitForFences(device, 1, &fence, VK_TRUE, UINT64_MAX), "vkWaitForFences (bind)");
	return 0;
}

/* The word that the compute shader writes at `i` in a round of `salt`. */
static uint32_t sparse_word(uint32_t i, uint32_t salt)
{
	return i * 2654435761u + salt;
}

static int sparse_frames(VkPhysicalDevice physical, VkDevice device, VkQueue queue, uint32_t qf)
{
	VkPhysicalDeviceMemoryProperties memory;
	vkGetPhysicalDeviceMemoryProperties(physical, &memory);
	const VkMemoryPropertyFlags host =
		VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;

	/* The sparse image: four blocks of the standard 2D shape. */
	const VkImageUsageFlags usage =
		VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT;
	uint32_t count = 1;
	VkSparseImageFormatProperties format;
	vkGetPhysicalDeviceSparseImageFormatProperties(physical, VK_FORMAT_R8G8B8A8_UNORM,
						       VK_IMAGE_TYPE_2D, VK_SAMPLE_COUNT_1_BIT, usage,
						       VK_IMAGE_TILING_OPTIMAL, &count, &format);
	if (count != 1) {
		printf("gs3-vk: sparse: %u sparse formats of RGBA8, not one\n", count);
		return 1;
	}
	printf("gs3-vk: sparse: the block of RGBA8 is %u by %u, flags 0x%x\n",
	       format.imageGranularity.width, format.imageGranularity.height, format.flags);
	if (format.imageGranularity.width != SPARSE_SIDE / 2 ||
	    format.imageGranularity.height != SPARSE_SIDE / 2) {
		printf("gs3-vk: sparse: the block is not the standard 128 by 128\n");
		return 1;
	}
	VkImageCreateInfo image_info = {
		.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
		.flags = VK_IMAGE_CREATE_SPARSE_BINDING_BIT | VK_IMAGE_CREATE_SPARSE_RESIDENCY_BIT,
		.imageType = VK_IMAGE_TYPE_2D,
		.format = VK_FORMAT_R8G8B8A8_UNORM,
		.extent = { SPARSE_SIDE, SPARSE_SIDE, 1 },
		.mipLevels = 1,
		.arrayLayers = 1,
		.samples = VK_SAMPLE_COUNT_1_BIT,
		.tiling = VK_IMAGE_TILING_OPTIMAL,
		.usage = usage,
		.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED,
	};
	VkImage image;
	TRY(vkCreateImage(device, &image_info, NULL, &image), "vkCreateImage (sparse)");
	VkMemoryRequirements req;
	vkGetImageMemoryRequirements(device, image, &req);
	VkSparseImageMemoryRequirements sparse_req[4];
	count = 4;
	vkGetImageSparseMemoryRequirements(device, image, &count, sparse_req);
	printf("gs3-vk: sparse: image: %llu bytes, alignment %llu, %u sparse requirements, the first of aspect 0x%x, mip tail from level %u\n",
	       (unsigned long long)req.size, (unsigned long long)req.alignment, count,
	       count ? sparse_req[0].formatProperties.aspectMask : 0,
	       count ? sparse_req[0].imageMipTailFirstLod : 0);
	if (count != 1 || sparse_req[0].formatProperties.aspectMask != VK_IMAGE_ASPECT_COLOR_BIT ||
	    sparse_req[0].imageMipTailFirstLod < 1) {
		printf("gs3-vk: sparse: the image needs more than its colour blocks\n");
		return 1;
	}
	const VkDeviceSize block = 65536;
	if (req.alignment > block || req.size > SPARSE_BLOCKS * block) {
		printf("gs3-vk: sparse: the image is not four blocks of 64 KiB\n");
		return 1;
	}
	int type = memory_type(&memory, req.memoryTypeBits, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT);
	if (type < 0)
		type = memory_type(&memory, req.memoryTypeBits, 0);
	if (type < 0) {
		printf("gs3-vk: sparse: no memory for the image\n");
		return 1;
	}
	VkMemoryAllocateInfo alloc = {
		.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
		.allocationSize = SPARSE_BLOCKS * block,
		.memoryTypeIndex = (uint32_t)type,
	};
	VkDeviceMemory image_memory;
	TRY(vkAllocateMemory(device, &alloc, NULL, &image_memory), "vkAllocateMemory (sparse)");
	VkSparseImageMemoryBind image_binds[SPARSE_BLOCKS];
	for (int b = 0; b < SPARSE_BLOCKS; b++)
		image_binds[b] = (VkSparseImageMemoryBind){
			.subresource = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 0 },
			.offset = { (b % 2) * (SPARSE_SIDE / 2), (b / 2) * (SPARSE_SIDE / 2), 0 },
			.extent = { SPARSE_SIDE / 2, SPARSE_SIDE / 2, 1 },
			.memory = image_memory,
			.memoryOffset = (VkDeviceSize)b * block,
		};
	VkImageViewCreateInfo view_info = {
		.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
		.image = image,
		.viewType = VK_IMAGE_VIEW_TYPE_2D,
		.format = VK_FORMAT_R8G8B8A8_UNORM,
		.subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 },
	};
	VkImageView view;
	TRY(vkCreateImageView(device, &view_info, NULL, &view), "vkCreateImageView (sparse)");
	VkSamplerCreateInfo sampler_info = {
		.sType = VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO,
		.magFilter = VK_FILTER_NEAREST,
		.minFilter = VK_FILTER_NEAREST,
		.mipmapMode = VK_SAMPLER_MIPMAP_MODE_NEAREST,
		.addressModeU = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
		.addressModeV = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
		.addressModeW = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
	};
	VkSampler sampler;
	TRY(vkCreateSampler(device, &sampler_info, NULL, &sampler), "vkCreateSampler (sparse)");

	/* The target of the sampling frame, linear, in memory the CPU maps. */
	VkImageCreateInfo target_info = image_info;
	target_info.flags = 0;
	target_info.tiling = VK_IMAGE_TILING_LINEAR;
	target_info.usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT;
	VkImage target;
	TRY(vkCreateImage(device, &target_info, NULL, &target), "vkCreateImage (target)");
	vkGetImageMemoryRequirements(device, target, &req);
	type = memory_type(&memory, req.memoryTypeBits, host);
	if (type < 0) {
		printf("gs3-vk: sparse: no host-visible memory for the target\n");
		return 1;
	}
	alloc.allocationSize = req.size;
	alloc.memoryTypeIndex = (uint32_t)type;
	VkDeviceMemory target_memory;
	TRY(vkAllocateMemory(device, &alloc, NULL, &target_memory), "vkAllocateMemory (target)");
	TRY(vkBindImageMemory(device, target, target_memory, 0), "vkBindImageMemory (target)");
	VkImageSubresource sub = { .aspectMask = VK_IMAGE_ASPECT_COLOR_BIT };
	VkSubresourceLayout layout;
	vkGetImageSubresourceLayout(device, target, &sub, &layout);
	view_info.image = target;
	VkImageView target_view;
	TRY(vkCreateImageView(device, &view_info, NULL, &target_view), "vkCreateImageView (target)");

	static const float quad[] = {
		-1.0f, -1.0f, 1.0f, -1.0f, -1.0f, 1.0f, 1.0f, -1.0f, 1.0f, 1.0f, -1.0f, 1.0f,
	};
	VkBuffer vbo;
	VkDeviceMemory vbo_memory;
	if (buffer(physical, device, sizeof(quad), VK_BUFFER_USAGE_VERTEX_BUFFER_BIT, quad, &vbo,
		   &vbo_memory))
		return 1;

	/* The descriptor sets: the sparse image with its sampler for the
	 * sampling frame, the sparse buffer for the compute shader. */
	VkDescriptorSetLayoutBinding tex_binding = {
		0, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, VK_SHADER_STAGE_FRAGMENT_BIT, NULL
	};
	VkDescriptorSetLayoutBinding buf_binding = {
		0, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1, VK_SHADER_STAGE_COMPUTE_BIT, NULL
	};
	VkDescriptorSetLayoutCreateInfo set_layout_info = {
		.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
		.bindingCount = 1,
		.pBindings = &tex_binding,
	};
	VkDescriptorSetLayout tex_layout, buf_layout;
	TRY(vkCreateDescriptorSetLayout(device, &set_layout_info, NULL, &tex_layout),
	    "vkCreateDescriptorSetLayout (texture)");
	set_layout_info.pBindings = &buf_binding;
	TRY(vkCreateDescriptorSetLayout(device, &set_layout_info, NULL, &buf_layout),
	    "vkCreateDescriptorSetLayout (buffer)");
	VkDescriptorPoolSize sizes[2] = {
		{ VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1 },
		{ VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1 },
	};
	VkDescriptorPoolCreateInfo pool_info = {
		.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO,
		.maxSets = 2,
		.poolSizeCount = 2,
		.pPoolSizes = sizes,
	};
	VkDescriptorPool descriptor_pool;
	TRY(vkCreateDescriptorPool(device, &pool_info, NULL, &descriptor_pool),
	    "vkCreateDescriptorPool");
	VkDescriptorSetLayout set_layouts[2] = { tex_layout, buf_layout };
	VkDescriptorSetAllocateInfo set_alloc = {
		.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
		.descriptorPool = descriptor_pool,
		.descriptorSetCount = 2,
		.pSetLayouts = set_layouts,
	};
	VkDescriptorSet sets[2];
	TRY(vkAllocateDescriptorSets(device, &set_alloc, sets), "vkAllocateDescriptorSets");
	VkDescriptorImageInfo image_desc = { sampler, view, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL };
	VkWriteDescriptorSet write = {
		.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
		.dstSet = sets[0],
		.dstBinding = 0,
		.descriptorCount = 1,
		.descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
		.pImageInfo = &image_desc,
	};
	vkUpdateDescriptorSets(device, 1, &write, 0, NULL);

	/* The two graphics pipelines. */
	VkShaderModule vs, pattern_fs, sample_fs, cs;
	if (shader(device, gs3_vk_vert, sizeof(gs3_vk_vert), &vs) ||
	    shader(device, gs3_vk_pattern_frag, sizeof(gs3_vk_pattern_frag), &pattern_fs) ||
	    shader(device, gs3_vk_sparse_frag, sizeof(gs3_vk_sparse_frag), &sample_fs) ||
	    shader(device, gs3_vk_sparse_comp, sizeof(gs3_vk_sparse_comp), &cs))
		return 1;
	VkPushConstantRange salt_range = {
		.stageFlags = VK_SHADER_STAGE_FRAGMENT_BIT,
		.size = sizeof(float),
	};
	VkPipelineLayoutCreateInfo layout_info = {
		.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
		.pushConstantRangeCount = 1,
		.pPushConstantRanges = &salt_range,
	};
	VkPipelineLayout pattern_layout, sample_layout, compute_layout;
	TRY(vkCreatePipelineLayout(device, &layout_info, NULL, &pattern_layout),
	    "vkCreatePipelineLayout (pattern)");
	VkPipelineLayoutCreateInfo sample_layout_info = {
		.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
		.setLayoutCount = 1,
		.pSetLayouts = &tex_layout,
	};
	TRY(vkCreatePipelineLayout(device, &sample_layout_info, NULL, &sample_layout),
	    "vkCreatePipelineLayout (sample)");
	VkPushConstantRange word_range = {
		.stageFlags = VK_SHADER_STAGE_COMPUTE_BIT,
		.size = sizeof(uint32_t),
	};
	VkPipelineLayoutCreateInfo compute_layout_info = {
		.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
		.setLayoutCount = 1,
		.pSetLayouts = &buf_layout,
		.pushConstantRangeCount = 1,
		.pPushConstantRanges = &word_range,
	};
	TRY(vkCreatePipelineLayout(device, &compute_layout_info, NULL, &compute_layout),
	    "vkCreatePipelineLayout (compute)");
	VkPipeline pattern_pipeline, sample_pipeline, compute_pipeline;
	if (sparse_pipeline(device, vs, pattern_fs, pattern_layout, SPARSE_SIDE, SPARSE_SIDE,
			    &pattern_pipeline) ||
	    sparse_pipeline(device, vs, sample_fs, sample_layout, SPARSE_SIDE, SPARSE_SIDE,
			    &sample_pipeline))
		return 1;
	VkComputePipelineCreateInfo compute_info = {
		.sType = VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO,
		.stage = { .sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
			   .stage = VK_SHADER_STAGE_COMPUTE_BIT, .module = cs, .pName = "main" },
		.layout = compute_layout,
	};
	TRY(vkCreateComputePipelines(device, VK_NULL_HANDLE, 1, &compute_info, NULL,
				     &compute_pipeline),
	    "vkCreateComputePipelines");

	VkCommandPoolCreateInfo cpool_info = {
		.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
		.flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT,
		.queueFamilyIndex = qf,
	};
	VkCommandPool pool;
	TRY(vkCreateCommandPool(device, &cpool_info, NULL, &pool), "vkCreateCommandPool");
	VkCommandBufferAllocateInfo cb_info = {
		.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
		.commandPool = pool,
		.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY,
		.commandBufferCount = 1,
	};
	VkCommandBuffer cb;
	TRY(vkAllocateCommandBuffers(device, &cb_info, &cb), "vkAllocateCommandBuffers");
	VkFenceCreateInfo fence_info = { .sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO };
	VkFence fence;
	TRY(vkCreateFence(device, &fence_info, NULL, &fence), "vkCreateFence");
	VkCommandBufferBeginInfo begin = {
		.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
		.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT,
	};
	uint8_t *pixels;
	TRY(vkMapMemory(device, target_memory, 0, VK_WHOLE_SIZE, 0, (void **)&pixels),
	    "vkMapMemory (target)");
	pixels += layout.offset;

	/* Two rounds: the top half bound, then all of it. */
	long failed = 0;
	for (int round = 0; round < 2; round++) {
		VkSparseImageMemoryBindInfo image_bind = {
			.image = image,
			.bindCount = 2,
			.pBinds = &image_binds[2 * round],
		};
		VkBindSparseInfo bind_info = {
			.sType = VK_STRUCTURE_TYPE_BIND_SPARSE_INFO,
			.imageBindCount = 1,
			.pImageBinds = &image_bind,
		};
		if (sparse_bind(device, queue, &bind_info, fence))
			return 1;
		printf("gs3-vk: sparse: round %d: %d of %d blocks bound\n", round + 1,
		       2 * (round + 1), SPARSE_BLOCKS);
		TRY(vkResetCommandBuffer(cb, 0), "vkResetCommandBuffer");
		TRY(vkBeginCommandBuffer(cb, &begin), "vkBeginCommandBuffer");
		sparse_barrier(cb, image, VK_IMAGE_LAYOUT_UNDEFINED,
			       VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
			       VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT, 0,
			       VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
			       VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT);
		vkCmdPushConstants(cb, pattern_layout, VK_SHADER_STAGE_FRAGMENT_BIT, 0, sizeof(float),
				   &sparse_salt[round]);
		sparse_draw(cb, view, pattern_pipeline, vbo);
		sparse_barrier(cb, image, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
			       VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
			       VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
			       VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT,
			       VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT,
			       VK_ACCESS_2_SHADER_SAMPLED_READ_BIT);
		sparse_barrier(cb, target, VK_IMAGE_LAYOUT_UNDEFINED,
			       VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
			       VK_PIPELINE_STAGE_2_HOST_BIT, 0,
			       VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
			       VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT);
		vkCmdBindDescriptorSets(cb, VK_PIPELINE_BIND_POINT_GRAPHICS, sample_layout, 0, 1,
					&sets[0], 0, NULL);
		sparse_draw(cb, target_view, sample_pipeline, vbo);
		sparse_barrier(cb, target, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
			       VK_IMAGE_LAYOUT_GENERAL,
			       VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
			       VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT, VK_PIPELINE_STAGE_2_HOST_BIT,
			       VK_ACCESS_2_HOST_READ_BIT);
		TRY(vkEndCommandBuffer(cb), "vkEndCommandBuffer");
		if (sparse_submit(device, queue, cb, fence))
			return 1;
		long wrong = 0, resident = 0, absent = 0;
		for (int y = 0; y < SPARSE_SIDE; y++)
			for (int x = 0; x < SPARSE_SIDE; x++) {
				/* Round 1 has the top half bound, round 2 all. */
				int bound = round == 1 || y < SPARSE_SIDE / 2;
				uint8_t want[4] = { 0, 0, 0, 0 };
				if (bound) {
					want[0] = (uint8_t)x;
					want[1] = (uint8_t)y;
					want[2] = sparse_salt_expect[round];
					want[3] = 255;
				}
				const uint8_t *p = &pixels[y * layout.rowPitch + x * 4];
				int same = 1;
				for (int c = 0; c < 4; c++)
					same &= abs((int)p[c] - (int)want[c]) <= 1;
				if (same) {
					if (bound)
						resident++;
					else
						absent++;
					continue;
				}
				if (wrong < 12)
					printf("gs3-vk: sparse: round %d: (%d, %d) is %u %u %u %u, not %u %u %u %u\n",
					       round + 1, x, y, p[0], p[1], p[2], p[3], want[0],
					       want[1], want[2], want[3]);
				wrong++;
			}
		printf("gs3-vk: sparse: round %d: %ld of %d pixels are wrong: %ld resident, %ld not resident\n",
		       round + 1, wrong, SPARSE_SIDE * SPARSE_SIDE, resident, absent);
		failed += wrong;
	}
	vkUnmapMemory(device, target_memory);

	/* The sparse buffer: four blocks, bound half and then all, each
	 * buffer block b at memory block 3 - b. */
	VkBufferCreateInfo buffer_info = {
		.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,
		.flags = VK_BUFFER_CREATE_SPARSE_BINDING_BIT | VK_BUFFER_CREATE_SPARSE_RESIDENCY_BIT,
		.size = SPARSE_BLOCKS * block,
		.usage = VK_BUFFER_USAGE_STORAGE_BUFFER_BIT,
	};
	VkBuffer words;
	TRY(vkCreateBuffer(device, &buffer_info, NULL, &words), "vkCreateBuffer (sparse)");
	vkGetBufferMemoryRequirements(device, words, &req);
	printf("gs3-vk: sparse: buffer: %llu bytes, alignment %llu\n", (unsigned long long)req.size,
	       (unsigned long long)req.alignment);
	if (req.alignment > block || block % req.alignment != 0 ||
	    req.size != SPARSE_BLOCKS * block) {
		printf("gs3-vk: sparse: the buffer is not four blocks of 64 KiB\n");
		return 1;
	}
	type = memory_type(&memory, req.memoryTypeBits, host);
	if (type < 0) {
		printf("gs3-vk: sparse: no host-visible memory for the buffer\n");
		return 1;
	}
	alloc.allocationSize = SPARSE_BLOCKS * block;
	alloc.memoryTypeIndex = (uint32_t)type;
	VkDeviceMemory words_memory;
	TRY(vkAllocateMemory(device, &alloc, NULL, &words_memory), "vkAllocateMemory (buffer)");
	uint32_t *mapped;
	TRY(vkMapMemory(device, words_memory, 0, VK_WHOLE_SIZE, 0, (void **)&mapped),
	    "vkMapMemory (buffer)");
	memset(mapped, 0, SPARSE_BLOCKS * block);
	VkSparseMemoryBind buffer_binds[SPARSE_BLOCKS];
	for (int b = 0; b < SPARSE_BLOCKS; b++)
		buffer_binds[b] = (VkSparseMemoryBind){
			.resourceOffset = (VkDeviceSize)b * block,
			.size = block,
			.memory = words_memory,
			.memoryOffset = (VkDeviceSize)(SPARSE_BLOCKS - 1 - b) * block,
		};
	VkDescriptorBufferInfo buffer_desc = { words, 0, VK_WHOLE_SIZE };
	write.dstSet = sets[1];
	write.descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
	write.pImageInfo = NULL;
	write.pBufferInfo = &buffer_desc;
	vkUpdateDescriptorSets(device, 1, &write, 0, NULL);
	const uint32_t per_block = (uint32_t)(block / sizeof(uint32_t));
	for (int round = 0; round < 2; round++) {
		VkSparseBufferMemoryBindInfo buffer_bind = {
			.buffer = words,
			.bindCount = 2,
			.pBinds = &buffer_binds[2 * round],
		};
		VkBindSparseInfo bind_info = {
			.sType = VK_STRUCTURE_TYPE_BIND_SPARSE_INFO,
			.bufferBindCount = 1,
			.pBufferBinds = &buffer_bind,
		};
		if (sparse_bind(device, queue, &bind_info, fence))
			return 1;
		/* Round 1 writes the two bound blocks, round 2 all four. */
		uint32_t n = 2 * (uint32_t)(round + 1) * per_block, salt = 0x5a5a0000u + (uint32_t)round;
		TRY(vkResetCommandBuffer(cb, 0), "vkResetCommandBuffer");
		TRY(vkBeginCommandBuffer(cb, &begin), "vkBeginCommandBuffer");
		vkCmdBindPipeline(cb, VK_PIPELINE_BIND_POINT_COMPUTE, compute_pipeline);
		vkCmdBindDescriptorSets(cb, VK_PIPELINE_BIND_POINT_COMPUTE, compute_layout, 0, 1,
					&sets[1], 0, NULL);
		vkCmdPushConstants(cb, compute_layout, VK_SHADER_STAGE_COMPUTE_BIT, 0,
				   sizeof(uint32_t), &salt);
		vkCmdDispatch(cb, n / 64, 1, 1);
		VkMemoryBarrier2 to_host = {
			.sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER_2,
			.srcStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT,
			.srcAccessMask = VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT,
			.dstStageMask = VK_PIPELINE_STAGE_2_HOST_BIT,
			.dstAccessMask = VK_ACCESS_2_HOST_READ_BIT,
		};
		VkDependencyInfo dep = {
			.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO,
			.memoryBarrierCount = 1,
			.pMemoryBarriers = &to_host,
		};
		vkCmdPipelineBarrier2(cb, &dep);
		TRY(vkEndCommandBuffer(cb), "vkEndCommandBuffer");
		if (sparse_submit(device, queue, cb, fence))
			return 1;
		long wrong = 0;
		for (uint32_t i = 0; i < n; i++) {
			uint32_t b = i / per_block;
			uint32_t got = mapped[(SPARSE_BLOCKS - 1 - b) * per_block + i % per_block];
			if (got == sparse_word(i, salt))
				continue;
			if (wrong < 12)
				printf("gs3-vk: sparse: buffer %d: word %u (block %u) is 0x%08x, not 0x%08x\n",
				       round + 1, i, b, got, sparse_word(i, salt));
			wrong++;
		}
		/* Round 1 leaves the memory of the unbound blocks as it was. */
		long stray = 0;
		if (round == 0)
			for (uint32_t i = 0; i < 2 * per_block; i++)
				stray += mapped[i] != 0;
		printf("gs3-vk: sparse: buffer %d: %ld of %u words are wrong, %ld words of unbound memory written\n",
		       round + 1, wrong, n, stray);
		failed += wrong + stray;
	}
	vkUnmapMemory(device, words_memory);
	if (failed == 0)
		printf("gs3-vk: sparse: the sparse image and buffer are right\n");

	vkDestroyFence(device, fence, NULL);
	vkDestroyCommandPool(device, pool, NULL);
	vkDestroyPipeline(device, pattern_pipeline, NULL);
	vkDestroyPipeline(device, sample_pipeline, NULL);
	vkDestroyPipeline(device, compute_pipeline, NULL);
	vkDestroyPipelineLayout(device, pattern_layout, NULL);
	vkDestroyPipelineLayout(device, sample_layout, NULL);
	vkDestroyPipelineLayout(device, compute_layout, NULL);
	vkDestroyShaderModule(device, vs, NULL);
	vkDestroyShaderModule(device, pattern_fs, NULL);
	vkDestroyShaderModule(device, sample_fs, NULL);
	vkDestroyShaderModule(device, cs, NULL);
	vkDestroyDescriptorPool(device, descriptor_pool, NULL);
	vkDestroyDescriptorSetLayout(device, tex_layout, NULL);
	vkDestroyDescriptorSetLayout(device, buf_layout, NULL);
	vkDestroyBuffer(device, words, NULL);
	vkFreeMemory(device, words_memory, NULL);
	vkDestroyBuffer(device, vbo, NULL);
	vkFreeMemory(device, vbo_memory, NULL);
	vkDestroyImageView(device, target_view, NULL);
	vkDestroyImage(device, target, NULL);
	vkFreeMemory(device, target_memory, NULL);
	vkDestroySampler(device, sampler, NULL);
	vkDestroyImageView(device, view, NULL);
	vkDestroyImage(device, image, NULL);
	vkFreeMemory(device, image_memory, NULL);
	return failed != 0;
}

/* The frames of asahi GZ26b2b: `gs3-vk layers` and `gs3-vk eight`, and of
 * GZ26b3: `gs3-vk eight32`. */
#define LAYERS 3
#define LSIDE 64
#define EIGHT 8

static uint8_t unorm(float f)
{
	return (uint8_t)(f * 255.0f + 0.5f);
}

static int near4(const uint8_t *p, const uint8_t *want)
{
	int same = 1;
	for (int c = 0; c < 4; c++)
		same &= abs((int)p[c] - (int)want[c]) <= 1;
	return same;
}

/* Whether frame_pipeline's attachments blend, each the sum of the shader's
 * colour and the attachment's (`gs3-vk blend32`, asahi GZ26b4). */
static int frame_blend;

/* A pipeline of the triangle of `vertices` with `vs` and `fs` into `count`
 * colour attachments of `formats`, over a framebuffer of `w` by `h`, of
 * `samples` samples, with the set of `set` when it is not null. */
static int frame_pipeline(VkDevice device, VkShaderModule vs, VkShaderModule fs, uint32_t count,
			  const VkFormat *formats, uint32_t w, uint32_t h,
			  VkSampleCountFlagBits samples, VkDescriptorSetLayout set,
			  VkPipelineLayout *layout, VkPipeline *pipeline)
{
	VkPipelineLayoutCreateInfo layout_info = {
		.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
		.setLayoutCount = set != VK_NULL_HANDLE,
		.pSetLayouts = &set,
	};
	TRY(vkCreatePipelineLayout(device, &layout_info, NULL, layout), "vkCreatePipelineLayout");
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
	VkViewport viewport = { 0, 0, (float)w, (float)h, 0, 1 };
	VkRect2D scissor = { { 0, 0 }, { w, h } };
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
		.rasterizationSamples = samples,
	};
	VkPipelineColorBlendAttachmentState blends[EIGHT];
	for (uint32_t i = 0; i < EIGHT; i++)
		blends[i] = (VkPipelineColorBlendAttachmentState){
			.blendEnable = frame_blend,
			.srcColorBlendFactor = VK_BLEND_FACTOR_ONE,
			.dstColorBlendFactor = VK_BLEND_FACTOR_ONE,
			.colorBlendOp = VK_BLEND_OP_ADD,
			.srcAlphaBlendFactor = VK_BLEND_FACTOR_ONE,
			.dstAlphaBlendFactor = VK_BLEND_FACTOR_ONE,
			.alphaBlendOp = VK_BLEND_OP_ADD,
			.colorWriteMask = VK_COLOR_COMPONENT_R_BIT | VK_COLOR_COMPONENT_G_BIT |
					  VK_COLOR_COMPONENT_B_BIT | VK_COLOR_COMPONENT_A_BIT,
		};
	VkPipelineColorBlendStateCreateInfo blend = {
		.sType = VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO,
		.attachmentCount = count,
		.pAttachments = blends,
	};
	VkPipelineRenderingCreateInfo rendering_info = {
		.sType = VK_STRUCTURE_TYPE_PIPELINE_RENDERING_CREATE_INFO,
		.colorAttachmentCount = count,
		.pColorAttachmentFormats = formats,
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
		.layout = *layout,
	};
	TRY(vkCreateGraphicsPipelines(device, VK_NULL_HANDLE, 1, &pipeline_info, NULL, pipeline),
	    "vkCreateGraphicsPipelines");
	return 0;
}

/* Record `record`'s commands into one command buffer, submit it and wait. */
static int submit_one(VkDevice device, VkQueue queue, uint32_t qf,
		      void (*record)(VkCommandBuffer, void *), void *data)
{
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
	record(cb, data);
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
	vkDestroyFence(device, fence, NULL);
	vkDestroyCommandPool(device, pool, NULL);
	return 0;
}

/* The render pass of a frame: `count` attachments of `images` and `views`
 * to the attachment layout (every layer), cleared to `clears`, the
 * triangle drawn `instances` times, and to the general layout for the
 * host. */
struct frame {
	uint32_t count, layers, instances, w, h;
	const VkImage *images;
	const VkImageView *views;
	const float (*clears)[4];
	VkPipeline pipeline;
	VkBuffer vbo;
};

static void record_frame(VkCommandBuffer cb, void *data)
{
	const struct frame *f = data;
	VkImageMemoryBarrier2 barriers[EIGHT];
	VkRenderingAttachmentInfo colours[EIGHT];
	for (uint32_t i = 0; i < f->count; i++) {
		barriers[i] = (VkImageMemoryBarrier2){
			.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2,
			.srcStageMask = VK_PIPELINE_STAGE_2_TOP_OF_PIPE_BIT,
			.dstStageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
			.dstAccessMask = VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT,
			.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED,
			.newLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
			.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
			.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
			.image = f->images[i],
			.subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, f->layers },
		};
		colours[i] = (VkRenderingAttachmentInfo){
			.sType = VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO,
			.imageView = f->views[i],
			.imageLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
			.loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR,
			.storeOp = VK_ATTACHMENT_STORE_OP_STORE,
		};
		memcpy(colours[i].clearValue.color.float32, f->clears[i], sizeof(f->clears[i]));
	}
	VkDependencyInfo dep = {
		.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO,
		.imageMemoryBarrierCount = f->count,
		.pImageMemoryBarriers = barriers,
	};
	vkCmdPipelineBarrier2(cb, &dep);
	VkRenderingInfo rendering = {
		.sType = VK_STRUCTURE_TYPE_RENDERING_INFO,
		.renderArea = { { 0, 0 }, { f->w, f->h } },
		.layerCount = f->layers,
		.colorAttachmentCount = f->count,
		.pColorAttachments = colours,
	};
	vkCmdBeginRendering(cb, &rendering);
	vkCmdBindPipeline(cb, VK_PIPELINE_BIND_POINT_GRAPHICS, f->pipeline);
	VkDeviceSize zero = 0;
	vkCmdBindVertexBuffers(cb, 0, 1, &f->vbo, &zero);
	vkCmdDraw(cb, 3, f->instances, 0, 0);
	vkCmdEndRendering(cb);
	for (uint32_t i = 0; i < f->count; i++) {
		barriers[i].srcStageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;
		barriers[i].srcAccessMask = VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT;
		barriers[i].dstStageMask = VK_PIPELINE_STAGE_2_HOST_BIT;
		barriers[i].dstAccessMask = VK_ACCESS_2_HOST_READ_BIT;
		barriers[i].oldLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL;
		barriers[i].newLayout = VK_IMAGE_LAYOUT_GENERAL;
	}
	vkCmdPipelineBarrier2(cb, &dep);
}

/* The points of `points` in one image of `w` by `h` with rows `pitch`
 * bytes apart: the triangle's colour `inside`, `outside` elsewhere. The
 * count of wrong points. */
static long check_points(const char *what, const uint8_t *pixels, VkDeviceSize pitch, int w,
			 int h, const uint8_t *inside, const uint8_t *outside)
{
	long wrong = 0;
	for (unsigned i = 0; i < sizeof(points) / sizeof(points[0]); i++) {
		const struct point *pt = &points[i];
		int x = (int)((pt->x + 1.0f) / 2.0f * w);
		int y = (int)((pt->y + 1.0f) / 2.0f * h);
		const uint8_t *want = pt->inside ? inside : outside;
		const uint8_t *p = &pixels[y * pitch + x * 4];
		if (!near4(p, want)) {
			wrong++;
			printf("gs3-vk: %s: (%d, %d) %s is %u %u %u %u, not %u %u %u %u\n", what, x, y,
			       pt->where, p[0], p[1], p[2], p[3], want[0], want[1], want[2], want[3]);
		}
	}
	return wrong;
}

/* The points of `points` in one RGBA32F image of `w` by `h` with rows
 * `pitch` bytes apart, each float exactly the triangle's `inside` or
 * `outside` elsewhere (GZ26b3: every value of the frame is exact in a
 * float). The count of wrong points. */
static long check_points_f32(const char *what, const uint8_t *pixels, VkDeviceSize pitch, int w,
			     int h, const float *inside, const float *outside)
{
	long wrong = 0;
	for (unsigned i = 0; i < sizeof(points) / sizeof(points[0]); i++) {
		const struct point *pt = &points[i];
		int x = (int)((pt->x + 1.0f) / 2.0f * w);
		int y = (int)((pt->y + 1.0f) / 2.0f * h);
		const float *want = pt->inside ? inside : outside;
		float p[4];
		memcpy(p, &pixels[y * pitch + x * 16], sizeof(p));
		if (memcmp(p, want, sizeof(p)) != 0) {
			wrong++;
			printf("gs3-vk: %s: (%d, %d) %s is %g %g %g %g, not %g %g %g %g\n", what, x, y,
			       pt->where, p[0], p[1], p[2], p[3], want[0], want[1], want[2], want[3]);
		}
	}
	return wrong;
}

/* `gs3-vk layers`: an RGBA8 image of three layers in optimal tiling,
 * rendered in one layered render pass of three layers: each layer cleared,
 * and the triangle drawn three times, each instance into its own layer
 * (`gl_Layer`) in a colour of that layer. The CPU reads every layer back
 * through VK_EXT_host_image_copy and checks the points of each. */
static int layered_frame(VkPhysicalDevice physical, VkDevice device, VkQueue queue, uint32_t qf)
{
	PFN_vkCopyImageToMemoryEXT copy =
		(PFN_vkCopyImageToMemoryEXT)vkGetDeviceProcAddr(device, "vkCopyImageToMemoryEXT");
	if (!copy) {
		printf("gs3-vk: layers: no vkCopyImageToMemoryEXT\n");
		return 1;
	}
	VkPhysicalDeviceMemoryProperties memory;
	vkGetPhysicalDeviceMemoryProperties(physical, &memory);
	VkImageCreateInfo image_info = {
		.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
		.imageType = VK_IMAGE_TYPE_2D,
		.format = VK_FORMAT_R8G8B8A8_UNORM,
		.extent = { LSIDE, LSIDE, 1 },
		.mipLevels = 1,
		.arrayLayers = LAYERS,
		.samples = VK_SAMPLE_COUNT_1_BIT,
		.tiling = VK_IMAGE_TILING_OPTIMAL,
		.usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_HOST_TRANSFER_BIT_EXT,
		.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED,
	};
	VkImage image;
	TRY(vkCreateImage(device, &image_info, NULL, &image), "vkCreateImage (layers)");
	VkMemoryRequirements req;
	vkGetImageMemoryRequirements(device, image, &req);
	int type = memory_type(&memory, req.memoryTypeBits, 0);
	if (type < 0) {
		printf("gs3-vk: layers: no memory for the image\n");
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
	VkImageViewCreateInfo view_info = {
		.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
		.image = image,
		.viewType = VK_IMAGE_VIEW_TYPE_2D_ARRAY,
		.format = VK_FORMAT_R8G8B8A8_UNORM,
		.subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, LAYERS },
	};
	VkImageView view;
	TRY(vkCreateImageView(device, &view_info, NULL, &view), "vkCreateImageView (layers)");
	VkBuffer vbo;
	VkDeviceMemory vbo_memory;
	if (buffer(physical, device, sizeof(vertices), VK_BUFFER_USAGE_VERTEX_BUFFER_BIT, vertices,
		   &vbo, &vbo_memory))
		return 1;
	VkShaderModule vs, fs;
	if (shader(device, gs3_vk_layer_vert, sizeof(gs3_vk_layer_vert), &vs) ||
	    shader(device, gs3_vk_layer_frag, sizeof(gs3_vk_layer_frag), &fs))
		return 1;
	VkFormat format = VK_FORMAT_R8G8B8A8_UNORM;
	VkPipelineLayout layout;
	VkPipeline pipeline;
	if (frame_pipeline(device, vs, fs, 1, &format, LSIDE, LSIDE, VK_SAMPLE_COUNT_1_BIT,
			   VK_NULL_HANDLE, &layout, &pipeline))
		return 1;
	const float clears[1][4] = { { clear_colour[0], clear_colour[1], clear_colour[2],
				       clear_colour[3] } };
	struct frame f = {
		.count = 1,
		.layers = LAYERS,
		.instances = LAYERS,
		.w = LSIDE,
		.h = LSIDE,
		.images = &image,
		.views = &view,
		.clears = clears,
		.pipeline = pipeline,
		.vbo = vbo,
	};
	if (submit_one(device, queue, qf, record_frame, &f))
		return 1;
	printf("gs3-vk: layers: the frame of %d layers is done, %llu bytes\n", LAYERS,
	       (unsigned long long)req.size);
	static uint8_t pixels[LAYERS][LSIDE * LSIDE * 4];
	VkImageToMemoryCopyEXT regions[LAYERS];
	for (int z = 0; z < LAYERS; z++)
		regions[z] = (VkImageToMemoryCopyEXT){
			.sType = VK_STRUCTURE_TYPE_IMAGE_TO_MEMORY_COPY_EXT,
			.pHostPointer = pixels[z],
			.imageSubresource = { VK_IMAGE_ASPECT_COLOR_BIT, 0, (uint32_t)z, 1 },
			.imageExtent = { LSIDE, LSIDE, 1 },
		};
	VkCopyImageToMemoryInfoEXT copy_info = {
		.sType = VK_STRUCTURE_TYPE_COPY_IMAGE_TO_MEMORY_INFO_EXT,
		.srcImage = image,
		.srcImageLayout = VK_IMAGE_LAYOUT_GENERAL,
		.regionCount = LAYERS,
		.pRegions = regions,
	};
	TRY(copy(device, &copy_info), "vkCopyImageToMemoryEXT");
	long wrong = 0;
	for (int z = 0; z < LAYERS; z++) {
		float d = 0.25f * (float)z;
		uint8_t inside[4] = { unorm(0.25f + d), unorm(1.0f - d), unorm(0.5f), 255 };
		char what[32];
		snprintf(what, sizeof(what), "layers: layer %d", z);
		wrong += check_points(what, pixels[z], LSIDE * 4, LSIDE, LSIDE, inside,
				      clear_expect);
	}
	unsigned total = LAYERS * (unsigned)(sizeof(points) / sizeof(points[0]));
	printf("gs3-vk: layers: %ld of %u points are wrong\n", wrong, total);
	if (wrong == 0)
		printf("gs3-vk: layers: each layer is cleared and has its triangle\n");
	vkDestroyPipeline(device, pipeline, NULL);
	vkDestroyPipelineLayout(device, layout, NULL);
	vkDestroyShaderModule(device, vs, NULL);
	vkDestroyShaderModule(device, fs, NULL);
	vkDestroyBuffer(device, vbo, NULL);
	vkFreeMemory(device, vbo_memory, NULL);
	vkDestroyImageView(device, view, NULL);
	vkDestroyImage(device, image, NULL);
	vkFreeMemory(device, image_memory, NULL);
	return wrong != 0;
}

/* The byte of sample `s` of pixel (x, y) of an RGBA32F image of 4 samples
 * and `w` pixels across in the GPU tiling: elements of 64 bytes, the 4
 * samples side by side, in tiles of 16 by 16 elements (16 KiB) in raster
 * order with the bits of x and y in turn inside. */
static size_t sample32_offset(int w, int x, int y, int s)
{
	int across = (w + 15) / 16;
	int tile = (y / 16) * across + x / 16;
	unsigned ix = (unsigned)(x % 16), iy = (unsigned)(y % 16), inside = 0;
	for (int bit = 0; ix || iy; bit += 2, ix >>= 1, iy >>= 1)
		inside |= (ix & 1) << bit | (iy & 1) << (bit + 1);
	return ((size_t)tile * 16 * 16 + inside) * 64 + (size_t)s * 16;
}

/* `gs3-vk eight`: eight RGBA8 images of 100 by 70 in linear tiling as the
 * eight colour attachments of one render pass, each cleared to a colour of
 * its own, and the triangle drawn once with a colour of its own into each
 * (GH14: the host's maxColorAttachments). The CPU maps each image and
 * checks its points. `eight32` (GZ26b3) makes the images RGBA32F, whose
 * last four attachments Mesa's driver spills. `blend32` (GZ26b4) is
 * `eight32` with each attachment blended, the triangle's colour added to
 * the clear, which the driver's epilog loads from a spilled attachment's
 * memory. `samples32` (GZ26b4) is `eight32` of 4 samples in optimal tiling,
 * every sample of each point checked in the image's memory. */
static int eight_frame(VkPhysicalDevice physical, VkDevice device, VkQueue queue, uint32_t qf,
		       const char *mode)
{
	const char *name = mode;
	const int wide = strcmp(mode, "eight") != 0;
	const int ms = strcmp(mode, "samples32") == 0;
	frame_blend = strcmp(mode, "blend32") == 0;
	const VkSampleCountFlagBits samples = ms ? VK_SAMPLE_COUNT_4_BIT : VK_SAMPLE_COUNT_1_BIT;
	const VkFormat format = wide ? VK_FORMAT_R32G32B32A32_SFLOAT : VK_FORMAT_R8G8B8A8_UNORM;
	VkPhysicalDeviceProperties props;
	vkGetPhysicalDeviceProperties(physical, &props);
	printf("gs3-vk: %s: maxColorAttachments %u\n", name, props.limits.maxColorAttachments);
	if (props.limits.maxColorAttachments < EIGHT) {
		printf("gs3-vk: %s: fewer than eight colour attachments\n", name);
		return 1;
	}
	VkPhysicalDeviceMemoryProperties memory;
	vkGetPhysicalDeviceMemoryProperties(physical, &memory);
	const VkMemoryPropertyFlags host =
		VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
	VkImage images[EIGHT];
	VkImageView views[EIGHT];
	VkDeviceMemory memories[EIGHT];
	VkSubresourceLayout layouts[EIGHT];
	VkFormat formats[EIGHT];
	float clears[EIGHT][4];
	for (int n = 0; n < EIGHT; n++) {
		formats[n] = format;
		clears[n][0] = 0.25f;
		clears[n][1] = (float)n / 8.0f;
		clears[n][2] = 0.75f;
		clears[n][3] = 1.0f;
		VkImageCreateInfo image_info = {
			.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
			.imageType = VK_IMAGE_TYPE_2D,
			.format = format,
			.extent = { WIDTH, HEIGHT, 1 },
			.mipLevels = 1,
			.arrayLayers = 1,
			.samples = samples,
			.tiling = ms ? VK_IMAGE_TILING_OPTIMAL : VK_IMAGE_TILING_LINEAR,
			.usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT,
			.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED,
		};
		TRY(vkCreateImage(device, &image_info, NULL, &images[n]), "vkCreateImage (eight)");
		VkMemoryRequirements req;
		vkGetImageMemoryRequirements(device, images[n], &req);
		int type = memory_type(&memory, req.memoryTypeBits, host);
		if (type < 0) {
			printf("gs3-vk: %s: no host-visible memory for an image\n", name);
			return 1;
		}
		VkMemoryAllocateInfo alloc = {
			.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
			.allocationSize = req.size,
			.memoryTypeIndex = (uint32_t)type,
		};
		TRY(vkAllocateMemory(device, &alloc, NULL, &memories[n]), "vkAllocateMemory");
		TRY(vkBindImageMemory(device, images[n], memories[n], 0), "vkBindImageMemory");
		VkImageSubresource sub = { .aspectMask = VK_IMAGE_ASPECT_COLOR_BIT };
		if (ms)
			memset(&layouts[n], 0, sizeof(layouts[n]));
		else
			vkGetImageSubresourceLayout(device, images[n], &sub, &layouts[n]);
		VkImageViewCreateInfo view_info = {
			.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
			.image = images[n],
			.viewType = VK_IMAGE_VIEW_TYPE_2D,
			.format = format,
			.subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 },
		};
		TRY(vkCreateImageView(device, &view_info, NULL, &views[n]), "vkCreateImageView");
	}
	VkBuffer vbo;
	VkDeviceMemory vbo_memory;
	if (buffer(physical, device, sizeof(vertices), VK_BUFFER_USAGE_VERTEX_BUFFER_BIT, vertices,
		   &vbo, &vbo_memory))
		return 1;
	VkShaderModule vs, fs;
	if (shader(device, gs3_vk_vert, sizeof(gs3_vk_vert), &vs) ||
	    shader(device, gs3_vk_eight_frag, sizeof(gs3_vk_eight_frag), &fs))
		return 1;
	VkPipelineLayout layout;
	VkPipeline pipeline;
	if (frame_pipeline(device, vs, fs, EIGHT, formats, WIDTH, HEIGHT, samples, VK_NULL_HANDLE,
			   &layout, &pipeline))
		return 1;
	frame_blend = 0;
	struct frame f = {
		.count = EIGHT,
		.layers = 1,
		.instances = 1,
		.w = WIDTH,
		.h = HEIGHT,
		.images = images,
		.views = views,
		.clears = (const float(*)[4])clears,
		.pipeline = pipeline,
		.vbo = vbo,
	};
	if (submit_one(device, queue, qf, record_frame, &f))
		return 1;
	printf("gs3-vk: %s: the frame of %d attachments is done\n", name, EIGHT);
	long wrong = 0;
	for (int n = 0; n < EIGHT; n++) {
		uint8_t *pixels;
		TRY(vkMapMemory(device, memories[n], 0, VK_WHOLE_SIZE, 0, (void **)&pixels),
		    "vkMapMemory");
		char what[32];
		snprintf(what, sizeof(what), "%s: attachment %d", name, n);
		if (ms) {
			float inside[4] = { (float)n / 8.0f, 1.0f - (float)n / 8.0f, 0.5f, 1.0f };
			for (unsigned i = 0; i < sizeof(points) / sizeof(points[0]); i++) {
				const struct point *pt = &points[i];
				int x = (int)((pt->x + 1.0f) / 2.0f * WIDTH);
				int y = (int)((pt->y + 1.0f) / 2.0f * HEIGHT);
				const float *want = pt->inside ? inside : clears[n];
				int bad = 0;
				for (int s = 0; s < 4; s++) {
					float p[4];
					memcpy(p, pixels + sample32_offset(WIDTH, x, y, s), sizeof(p));
					if (memcmp(p, want, sizeof(p)) != 0) {
						bad = 1;
						printf("gs3-vk: %s: (%d, %d) %s sample %d is %g %g %g %g, not %g %g %g %g\n",
						       what, x, y, pt->where, s, p[0], p[1], p[2], p[3],
						       want[0], want[1], want[2], want[3]);
					}
				}
				wrong += bad;
			}
		} else if (wide) {
			float inside[4] = { (float)n / 8.0f, 1.0f - (float)n / 8.0f, 0.5f, 1.0f };
			if (strcmp(mode, "blend32") == 0)
				for (int c = 0; c < 4; c++)
					inside[c] += clears[n][c];
			wrong += check_points_f32(what, pixels + layouts[n].offset,
						  layouts[n].rowPitch, WIDTH, HEIGHT, inside, clears[n]);
		} else {
			uint8_t inside[4] = { unorm((float)n / 8.0f), unorm(1.0f - (float)n / 8.0f),
					      unorm(0.5f), 255 };
			uint8_t outside[4] = { unorm(clears[n][0]), unorm(clears[n][1]),
					       unorm(clears[n][2]), 255 };
			wrong += check_points(what, pixels + layouts[n].offset, layouts[n].rowPitch,
					      WIDTH, HEIGHT, inside, outside);
		}
		vkUnmapMemory(device, memories[n]);
	}
	unsigned total = EIGHT * (unsigned)(sizeof(points) / sizeof(points[0]));
	printf("gs3-vk: %s: %ld of %u points are wrong\n", name, wrong, total);
	if (wrong == 0)
		printf("gs3-vk: %s: each attachment is cleared and has its triangle\n", name);
	vkDestroyPipeline(device, pipeline, NULL);
	vkDestroyPipelineLayout(device, layout, NULL);
	vkDestroyShaderModule(device, vs, NULL);
	vkDestroyShaderModule(device, fs, NULL);
	vkDestroyBuffer(device, vbo, NULL);
	vkFreeMemory(device, vbo_memory, NULL);
	for (int n = 0; n < EIGHT; n++) {
		vkDestroyImageView(device, views[n], NULL);
		vkDestroyImage(device, images[n], NULL);
		vkFreeMemory(device, memories[n], NULL);
	}
	return wrong != 0;
}

/* The frame of asahi GZ26b2c: `gs3-vk samples`. */
#define SSIDE 64
#define SAMPLES 4
/* A pixel's 4 samples of 4 bytes, and the pixels of a 16 KiB tile. */
#define SELEMENT 16
#define STILE 32

/* The standard locations of 4 samples in a pixel (Vulkan's), in 1/16. */
static const int sample_at[SAMPLES][2] = { { 6, 2 }, { 14, 6 }, { 2, 10 }, { 10, 14 } };
/* The second triangle, in the top left corner, and its colour. */
static const float vertices_two[] = {
	-0.95f, -0.95f, -0.2f, -0.95f, -0.95f, -0.2f,
};
static const uint8_t two_expect[4] = { 0, 255, 64, 255 };

/* Which side of the edge from (ax, ay) to (bx, by) the point (x, y) is on,
 * in pixels of the image. */
static double edge(double ax, double ay, double bx, double by, double x, double y)
{
	return (bx - ax) * (y - ay) - (by - ay) * (x - ax);
}

/* Whether the triangle of `tri` covers the point (x, y) of an image of
 * SSIDE by SSIDE: 1 inside, 0 outside, -1 too near an edge to say. */
static int covers(const float *tri, double x, double y)
{
	double v[3][2];
	for (int i = 0; i < 3; i++) {
		v[i][0] = (tri[2 * i] + 1.0) / 2.0 * SSIDE;
		v[i][1] = (tri[2 * i + 1] + 1.0) / 2.0 * SSIDE;
	}
	int out = 0;
	double sign = edge(v[0][0], v[0][1], v[1][0], v[1][1], v[2][0], v[2][1]) > 0 ? 1.0 : -1.0;
	for (int i = 0; i < 3; i++) {
		const double *a = v[i], *b = v[(i + 1) % 3];
		double e = sign * edge(a[0], a[1], b[0], b[1], x, y);
		double len2 = (b[0] - a[0]) * (b[0] - a[0]) + (b[1] - a[1]) * (b[1] - a[1]);
		/* Nearer than 1/100 of a pixel. */
		if (e * e < 1e-4 * len2)
			return -1;
		if (e < 0)
			out = 1;
	}
	return !out;
}

/* The byte of sample `s` of pixel (x, y) in the GPU-tiled image. */
static size_t sample_offset(int x, int y, int s)
{
	int tile = (y / STILE) * (SSIDE / STILE) + x / STILE;
	unsigned ix = (unsigned)(x % STILE), iy = (unsigned)(y % STILE), inside = 0;
	for (int bit = 0; ix || iy; bit += 2, ix >>= 1, iy >>= 1)
		inside |= (ix & 1) << bit | (iy & 1) << (bit + 1);
	return ((size_t)tile * STILE * STILE + inside) * SELEMENT + (size_t)s * 4;
}

struct samples_pass {
	VkImage image;
	VkImageView view;
	VkPipeline tri, two;
	VkBuffer vbo, vbo_two;
};

static void record_samples(VkCommandBuffer cb, void *data)
{
	const struct samples_pass *p = data;
	VkImageMemoryBarrier2 barrier = {
		.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2,
		.srcStageMask = VK_PIPELINE_STAGE_2_TOP_OF_PIPE_BIT,
		.dstStageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
		.dstAccessMask = VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT,
		.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED,
		.newLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
		.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
		.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
		.image = p->image,
		.subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 },
	};
	VkDependencyInfo dep = {
		.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO,
		.imageMemoryBarrierCount = 1,
		.pImageMemoryBarriers = &barrier,
	};
	vkCmdPipelineBarrier2(cb, &dep);
	/* The first render pass: the clear and the triangle. */
	VkRenderingAttachmentInfo colour = {
		.sType = VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO,
		.imageView = p->view,
		.imageLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
		.loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR,
		.storeOp = VK_ATTACHMENT_STORE_OP_STORE,
	};
	memcpy(colour.clearValue.color.float32, clear_colour, sizeof(clear_colour));
	VkRenderingInfo rendering = {
		.sType = VK_STRUCTURE_TYPE_RENDERING_INFO,
		.renderArea = { { 0, 0 }, { SSIDE, SSIDE } },
		.layerCount = 1,
		.colorAttachmentCount = 1,
		.pColorAttachments = &colour,
	};
	VkDeviceSize zero = 0;
	vkCmdBeginRendering(cb, &rendering);
	vkCmdBindPipeline(cb, VK_PIPELINE_BIND_POINT_GRAPHICS, p->tri);
	vkCmdBindVertexBuffers(cb, 0, 1, &p->vbo, &zero);
	vkCmdDraw(cb, 3, 1, 0, 0);
	vkCmdEndRendering(cb);
	/* The second render pass loads the image and draws the second
	 * triangle. */
	barrier.srcStageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;
	barrier.srcAccessMask = VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT;
	barrier.dstAccessMask =
		VK_ACCESS_2_COLOR_ATTACHMENT_READ_BIT | VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT;
	barrier.oldLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL;
	vkCmdPipelineBarrier2(cb, &dep);
	colour.loadOp = VK_ATTACHMENT_LOAD_OP_LOAD;
	vkCmdBeginRendering(cb, &rendering);
	vkCmdBindPipeline(cb, VK_PIPELINE_BIND_POINT_GRAPHICS, p->two);
	vkCmdBindVertexBuffers(cb, 0, 1, &p->vbo_two, &zero);
	vkCmdDraw(cb, 3, 1, 0, 0);
	vkCmdEndRendering(cb);
	/* To the host. */
	barrier.dstStageMask = VK_PIPELINE_STAGE_2_HOST_BIT;
	barrier.dstAccessMask = VK_ACCESS_2_HOST_READ_BIT;
	barrier.newLayout = VK_IMAGE_LAYOUT_GENERAL;
	vkCmdPipelineBarrier2(cb, &dep);
}

/* `gs3-vk samples`: an RGBA8 image of 4 samples, cleared and given the
 * triangle in one render pass, loaded by a second that draws a second
 * triangle. The CPU reads every sample from the image's memory and checks
 * it against the triangles' cover of its standard location. */
static int samples_frame(VkPhysicalDevice physical, VkDevice device, VkQueue queue, uint32_t qf)
{
	VkPhysicalDeviceProperties props;
	vkGetPhysicalDeviceProperties(physical, &props);
	printf("gs3-vk: samples: standardSampleLocations %u\n",
	       props.limits.standardSampleLocations);
	VkPhysicalDeviceMemoryProperties memory;
	vkGetPhysicalDeviceMemoryProperties(physical, &memory);
	VkImageCreateInfo image_info = {
		.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
		.imageType = VK_IMAGE_TYPE_2D,
		.format = VK_FORMAT_R8G8B8A8_UNORM,
		.extent = { SSIDE, SSIDE, 1 },
		.mipLevels = 1,
		.arrayLayers = 1,
		.samples = VK_SAMPLE_COUNT_4_BIT,
		.tiling = VK_IMAGE_TILING_OPTIMAL,
		.usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT,
		.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED,
	};
	struct samples_pass p = { 0 };
	TRY(vkCreateImage(device, &image_info, NULL, &p.image), "vkCreateImage (samples)");
	VkMemoryRequirements req;
	vkGetImageMemoryRequirements(device, p.image, &req);
	int type = memory_type(&memory, req.memoryTypeBits,
			       VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT |
				       VK_MEMORY_PROPERTY_HOST_COHERENT_BIT);
	if (type < 0 || req.size < (VkDeviceSize)SSIDE * SSIDE * SELEMENT) {
		printf("gs3-vk: samples: no host-visible memory of %llu bytes for the image\n",
		       (unsigned long long)req.size);
		return 1;
	}
	VkMemoryAllocateInfo alloc = {
		.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
		.allocationSize = req.size,
		.memoryTypeIndex = (uint32_t)type,
	};
	VkDeviceMemory image_memory;
	TRY(vkAllocateMemory(device, &alloc, NULL, &image_memory), "vkAllocateMemory");
	TRY(vkBindImageMemory(device, p.image, image_memory, 0), "vkBindImageMemory");
	VkImageViewCreateInfo view_info = {
		.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
		.image = p.image,
		.viewType = VK_IMAGE_VIEW_TYPE_2D,
		.format = VK_FORMAT_R8G8B8A8_UNORM,
		.subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 },
	};
	TRY(vkCreateImageView(device, &view_info, NULL, &p.view), "vkCreateImageView (samples)");
	VkDeviceMemory vbo_memory, two_memory;
	if (buffer(physical, device, sizeof(vertices), VK_BUFFER_USAGE_VERTEX_BUFFER_BIT, vertices,
		   &p.vbo, &vbo_memory) ||
	    buffer(physical, device, sizeof(vertices_two), VK_BUFFER_USAGE_VERTEX_BUFFER_BIT,
		   vertices_two, &p.vbo_two, &two_memory))
		return 1;
	VkShaderModule vs, tri_fs, two_fs;
	if (shader(device, gs3_vk_vert, sizeof(gs3_vk_vert), &vs) ||
	    shader(device, gs3_vk_samples_tri_frag, sizeof(gs3_vk_samples_tri_frag), &tri_fs) ||
	    shader(device, gs3_vk_samples_two_frag, sizeof(gs3_vk_samples_two_frag), &two_fs))
		return 1;
	VkFormat format = VK_FORMAT_R8G8B8A8_UNORM;
	VkPipelineLayout tri_layout, two_layout;
	if (frame_pipeline(device, vs, tri_fs, 1, &format, SSIDE, SSIDE, VK_SAMPLE_COUNT_4_BIT,
			   VK_NULL_HANDLE, &tri_layout, &p.tri) ||
	    frame_pipeline(device, vs, two_fs, 1, &format, SSIDE, SSIDE, VK_SAMPLE_COUNT_4_BIT,
			   VK_NULL_HANDLE, &two_layout, &p.two))
		return 1;
	if (submit_one(device, queue, qf, record_samples, &p))
		return 1;
	printf("gs3-vk: samples: the frame of %d samples is done, %llu bytes\n", SAMPLES,
	       (unsigned long long)req.size);
	const uint8_t *bytes;
	TRY(vkMapMemory(device, image_memory, 0, VK_WHOLE_SIZE, 0, (void **)&bytes),
	    "vkMapMemory");
	long wrong = 0, near = 0, mixed = 0, inside = 0, second = 0;
	for (int y = 0; y < SSIDE; y++)
		for (int x = 0; x < SSIDE; x++) {
			int seen[2] = { 0, 0 };
			for (int s = 0; s < SAMPLES; s++) {
				double sx = x + sample_at[s][0] / 16.0, sy = y + sample_at[s][1] / 16.0;
				int c2 = covers(vertices_two, sx, sy), c1 = covers(vertices, sx, sy);
				const uint8_t *got = bytes + sample_offset(x, y, s);
				if (c2 < 0 || (c2 == 0 && c1 < 0)) {
					near++;
					continue;
				}
				const uint8_t *want = c2	? two_expect
						      : c1 ? tri_expect
							   : clear_expect;
				second += c2;
				seen[c1 && !c2]++;
				if (!near4(got, want)) {
					if (wrong < 16)
						printf("gs3-vk: samples: (%d, %d) sample %d is %u %u %u %u, not %u %u %u %u\n",
						       x, y, s, got[0], got[1], got[2], got[3], want[0],
						       want[1], want[2], want[3]);
					wrong++;
				}
			}
			mixed += seen[0] && seen[1];
			inside += seen[1] == SAMPLES;
		}
	vkUnmapMemory(device, image_memory);
	unsigned total = SSIDE * SSIDE * SAMPLES;
	printf("gs3-vk: samples: %ld of %u samples are wrong, %ld on an edge\n", wrong, total, near);
	printf("gs3-vk: samples: %ld pixels inside, %ld pixels of both colours, %ld samples of the second triangle\n",
	       inside, mixed, second);
	int ok = wrong == 0 && mixed > 0 && inside > 0 && second > 0;
	if (ok)
		printf("gs3-vk: samples: every sample is read back as its location's cover\n");
	vkDestroyPipeline(device, p.tri, NULL);
	vkDestroyPipeline(device, p.two, NULL);
	vkDestroyPipelineLayout(device, tri_layout, NULL);
	vkDestroyPipelineLayout(device, two_layout, NULL);
	vkDestroyShaderModule(device, vs, NULL);
	vkDestroyShaderModule(device, tri_fs, NULL);
	vkDestroyShaderModule(device, two_fs, NULL);
	vkDestroyBuffer(device, p.vbo, NULL);
	vkDestroyBuffer(device, p.vbo_two, NULL);
	vkFreeMemory(device, vbo_memory, NULL);
	vkFreeMemory(device, two_memory, NULL);
	vkDestroyImageView(device, p.view, NULL);
	vkDestroyImage(device, p.image, NULL);
	vkFreeMemory(device, image_memory, NULL);
	return !ok;
}

/* The occlusion frames of `gs3-vk oq` (GZ25b). Four quads of the frame of
 * WIDTH by HEIGHT, each two triangles of vertices 4q to 4q + 3 and indices
 * 6q to 6q + 5: the left half, the top right quarter, the bottom right
 * quarter, and one wholly right of the frame. Their edges are on pixel
 * edges, so each covers its pixels exactly. */
#define OQ_QUADS 4
#define OQ_LEFT 1
#define OQ_TOP_RIGHT 2
#define OQ_BOTTOM_RIGHT 4
#define OQ_DRAWS 4

static const float oq_vertices[OQ_QUADS * 8] = {
	-1.0f, -1.0f, 0.0f, -1.0f, -1.0f, 1.0f, 0.0f, 1.0f, /* the left half */
	0.0f,  -1.0f, 1.0f, -1.0f, 0.0f,  0.0f, 1.0f, 0.0f, /* the top right quarter */
	0.0f,  0.0f,  1.0f, 0.0f,  0.0f,  1.0f, 1.0f, 1.0f, /* the bottom right quarter */
	1.5f,  -1.0f, 2.5f, -1.0f, 1.5f,  1.0f, 2.5f, 1.0f, /* outside the frame */
};

/* The regions of the pixel at (x, y), as OQ_ bits. */
static int oq_region(int x, int y)
{
	if (x < WIDTH / 2)
		return OQ_LEFT;
	return y < HEIGHT / 2 ? OQ_TOP_RIGHT : OQ_BOTTOM_RIGHT;
}

/* The samples of the regions of `mask`. */
static uint64_t oq_samples(int mask)
{
	uint64_t n = 0;
	for (int y = 0; y < HEIGHT; y++)
		for (int x = 0; x < WIDTH; x++)
			n += (oq_region(x, y) & mask) != 0;
	return n;
}

/* A device of `physical` for the occlusion frames: precise occlusion
 * queries, draws with a count from a buffer (multiDrawIndirect and
 * drawIndirectCount) and, when `robust`, robustBufferAccess, with
 * robustBufferAccess2 of VK_EXT_robustness2 when the device has it (which
 * makes the indices past the end of the bound buffer zero). */
static int oq_device(VkPhysicalDevice physical, uint32_t qf, int robust, VkDevice *out)
{
	uint32_t n = 0;
	TRY(vkEnumerateDeviceExtensionProperties(physical, NULL, &n, NULL),
	    "vkEnumerateDeviceExtensionProperties");
	VkExtensionProperties *ext = calloc(n ? n : 1, sizeof(*ext));
	if (!ext)
		return 1;
	TRY(vkEnumerateDeviceExtensionProperties(physical, NULL, &n, ext),
	    "vkEnumerateDeviceExtensionProperties");
	int has_robustness2 = 0;
	for (uint32_t i = 0; i < n; i++)
		has_robustness2 |= strcmp(ext[i].extensionName, VK_EXT_ROBUSTNESS_2_EXTENSION_NAME) == 0;
	free(ext);
	VkPhysicalDeviceRobustness2FeaturesEXT robustness2 = {
		.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_ROBUSTNESS_2_FEATURES_EXT,
	};
	VkPhysicalDeviceVulkan12Features v12 = {
		.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES,
		.pNext = has_robustness2 ? (void *)&robustness2 : NULL,
	};
	VkPhysicalDeviceFeatures2 features = {
		.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2,
		.pNext = &v12,
	};
	vkGetPhysicalDeviceFeatures2(physical, &features);
	VkPhysicalDeviceFeatures *f = &features.features;
	if (!robust)
		printf("gs3-vk: oq: occlusionQueryPrecise %u, multiDrawIndirect %u, drawIndirectCount %u\n",
		       f->occlusionQueryPrecise, f->multiDrawIndirect, v12.drawIndirectCount);
	else
		printf("gs3-vk: oq: robustBufferAccess %u, VK_EXT_robustness2 %d, robustBufferAccess2 %u\n",
		       f->robustBufferAccess, has_robustness2, robustness2.robustBufferAccess2);
	if (!f->occlusionQueryPrecise || !f->multiDrawIndirect || !v12.drawIndirectCount ||
	    (robust && !f->robustBufferAccess)) {
		printf("gs3-vk: oq: the device lacks a feature of the occlusion frames\n");
		return 1;
	}
	int robust2 = robust && has_robustness2 && robustness2.robustBufferAccess2;
	robustness2 = (VkPhysicalDeviceRobustness2FeaturesEXT){
		.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_ROBUSTNESS_2_FEATURES_EXT,
		.robustBufferAccess2 = VK_TRUE,
	};
	VkPhysicalDeviceVulkan13Features v13 = {
		.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES,
		.pNext = robust2 ? (void *)&robustness2 : NULL,
		.dynamicRendering = VK_TRUE,
		.synchronization2 = VK_TRUE,
	};
	v12 = (VkPhysicalDeviceVulkan12Features){
		.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES,
		.pNext = &v13,
		.drawIndirectCount = VK_TRUE,
	};
	memset(f, 0, sizeof(*f));
	f->occlusionQueryPrecise = VK_TRUE;
	f->multiDrawIndirect = VK_TRUE;
	f->robustBufferAccess = robust ? VK_TRUE : VK_FALSE;
	features.pNext = &v12;
	float priority = 1.0f;
	VkDeviceQueueCreateInfo queue_info = {
		.sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,
		.queueFamilyIndex = qf,
		.queueCount = 1,
		.pQueuePriorities = &priority,
	};
	const char *extensions[] = { VK_EXT_ROBUSTNESS_2_EXTENSION_NAME };
	VkDeviceCreateInfo device_info = {
		.sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
		.pNext = &features,
		.queueCreateInfoCount = 1,
		.pQueueCreateInfos = &queue_info,
		.enabledExtensionCount = robust2 ? 1 : 0,
		.ppEnabledExtensionNames = robust2 ? extensions : NULL,
	};
	TRY(vkCreateDevice(physical, &device_info, NULL, out), "vkCreateDevice (oq)");
	printf("gs3-vk: oq: the %s device is created\n", robust ? "robust" : "first");
	return 0;
}

enum oq_kind { OQ_QUERY, OQ_COUNT, OQ_ROBUST };

/* One occlusion frame on `device`: a clear, the draws of `kind` in the
 * tri colour inside query 0 (precise), and for OQ_QUERY two more queries:
 * the quad outside the frame (precise, query 1) and the left half again
 * without the precise bit (query 2). The results are read by the CPU and
 * copied by vkCmdCopyQueryPoolResults into a buffer, and every pixel is
 * checked: the tri colour inside the regions of `drawn`, else the clear
 * colour. */
static int oq_frame(VkPhysicalDevice physical, VkDevice device, uint32_t qf, enum oq_kind kind,
		    int drawn)
{
	static const char *const names[] = { "query", "count", "robust" };
	const char *name = names[kind];
	VkQueue queue;
	vkGetDeviceQueue(device, qf, 0, &queue);
	VkPhysicalDeviceMemoryProperties memory;
	vkGetPhysicalDeviceMemoryProperties(physical, &memory);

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
	TRY(vkCreateImage(device, &image_info, NULL, &image), "vkCreateImage (oq)");
	VkMemoryRequirements req;
	vkGetImageMemoryRequirements(device, image, &req);
	int type = memory_type(&memory, req.memoryTypeBits,
			       VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT |
				       VK_MEMORY_PROPERTY_HOST_COHERENT_BIT);
	if (type < 0) {
		printf("gs3-vk: oq: no host-visible memory for the image\n");
		return 1;
	}
	VkMemoryAllocateInfo alloc = {
		.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
		.allocationSize = req.size,
		.memoryTypeIndex = (uint32_t)type,
	};
	VkDeviceMemory image_memory;
	TRY(vkAllocateMemory(device, &alloc, NULL, &image_memory), "vkAllocateMemory (oq)");
	TRY(vkBindImageMemory(device, image, image_memory, 0), "vkBindImageMemory (oq)");
	VkImageSubresource sub = { .aspectMask = VK_IMAGE_ASPECT_COLOR_BIT };
	VkSubresourceLayout layout;
	vkGetImageSubresourceLayout(device, image, &sub, &layout);
	VkImageViewCreateInfo view_info = {
		.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
		.image = image,
		.viewType = VK_IMAGE_VIEW_TYPE_2D,
		.format = VK_FORMAT_R8G8B8A8_UNORM,
		.subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 },
	};
	VkImageView view;
	TRY(vkCreateImageView(device, &view_info, NULL, &view), "vkCreateImageView (oq)");

	/* The vertices and indices of the four quads; the draws of the count
	 * frame and the count; the copy of the results. */
	uint32_t indices[OQ_QUADS * 6];
	for (uint32_t q = 0; q < OQ_QUADS; q++) {
		static const uint32_t corner[6] = { 0, 1, 2, 2, 1, 3 };
		for (int i = 0; i < 6; i++)
			indices[q * 6 + i] = q * 4 + corner[i];
	}
	/* Draw 0 the left half, draw 1 the top right quarter, draws 2 and 3
	 * the bottom right quarter, which a count of 2 leaves out. */
	VkDrawIndexedIndirectCommand draws[OQ_DRAWS] = {
		{ 6, 1, 0, 0, 0 },
		{ 6, 1, 6, 0, 0 },
		{ 6, 1, 12, 0, 0 },
		{ 6, 1, 12, 0, 0 },
	};
	const uint32_t count = 2;
	VkBuffer vbo, ibo, indirect, counter, results;
	VkDeviceMemory vbo_memory, ibo_memory, indirect_memory, counter_memory, results_memory;
	uint64_t no_results[3] = { ~0ull, ~0ull, ~0ull };
	if (buffer(physical, device, sizeof(oq_vertices), VK_BUFFER_USAGE_VERTEX_BUFFER_BIT,
		   oq_vertices, &vbo, &vbo_memory) ||
	    buffer(physical, device, sizeof(draws), VK_BUFFER_USAGE_INDIRECT_BUFFER_BIT, draws,
		   &indirect, &indirect_memory) ||
	    buffer(physical, device, sizeof(count), VK_BUFFER_USAGE_INDIRECT_BUFFER_BIT, &count,
		   &counter, &counter_memory) ||
	    buffer(physical, device, sizeof(no_results), VK_BUFFER_USAGE_TRANSFER_DST_BIT,
		   no_results, &results, &results_memory))
		return 1;
	/* The index buffer of the robust frame is the six indices of the left
	 * half and no more, at the start of a page of its own memory, and the
	 * draw reads 18: twelve past its end. The memory past the end holds
	 * the indices of the two right quarters, so an index read there, and
	 * not zero, draws the right half. */
	VkDeviceSize ibo_size = kind == OQ_ROBUST ? 6 * sizeof(uint32_t) : sizeof(indices);
	if (kind != OQ_ROBUST) {
		if (buffer(physical, device, ibo_size, VK_BUFFER_USAGE_INDEX_BUFFER_BIT, indices,
			   &ibo, &ibo_memory))
			return 1;
	} else {
		VkBufferCreateInfo ibo_info = {
			.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,
			.size = ibo_size,
			.usage = VK_BUFFER_USAGE_INDEX_BUFFER_BIT,
		};
		TRY(vkCreateBuffer(device, &ibo_info, NULL, &ibo), "vkCreateBuffer (oq index)");
		vkGetBufferMemoryRequirements(device, ibo, &req);
		type = memory_type(&memory, req.memoryTypeBits,
				   VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT |
					   VK_MEMORY_PROPERTY_HOST_COHERENT_BIT);
		if (type < 0) {
			printf("gs3-vk: oq: no host-visible memory for the index buffer\n");
			return 1;
		}
		alloc.allocationSize = req.size > 4096 ? req.size : 4096;
		alloc.memoryTypeIndex = (uint32_t)type;
		TRY(vkAllocateMemory(device, &alloc, NULL, &ibo_memory), "vkAllocateMemory (oq index)");
		TRY(vkBindBufferMemory(device, ibo, ibo_memory, 0), "vkBindBufferMemory (oq index)");
		uint32_t *words;
		TRY(vkMapMemory(device, ibo_memory, 0, VK_WHOLE_SIZE, 0, (void **)&words),
		    "vkMapMemory (oq index)");
		memcpy(words, indices, 18 * sizeof(uint32_t));
		vkUnmapMemory(device, ibo_memory);
		printf("gs3-vk: oq: robust: an index buffer of %llu bytes in %llu bytes of memory, the 12 indices of the right half past its end\n",
		       (unsigned long long)ibo_size, (unsigned long long)alloc.allocationSize);
	}

	/* The pipeline: gs3-vk's shaders, one colour from a push constant. */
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
	    "vkCreatePipelineLayout (oq)");
	VkPipeline pipeline;
	if (sparse_pipeline(device, vs, fs, pipeline_layout, WIDTH, HEIGHT, &pipeline))
		return 1;

	const uint32_t queries = kind == OQ_QUERY ? 3 : 1;
	VkQueryPoolCreateInfo pool_info = {
		.sType = VK_STRUCTURE_TYPE_QUERY_POOL_CREATE_INFO,
		.queryType = VK_QUERY_TYPE_OCCLUSION,
		.queryCount = queries,
	};
	VkQueryPool query_pool;
	TRY(vkCreateQueryPool(device, &pool_info, NULL, &query_pool), "vkCreateQueryPool");

	VkCommandPoolCreateInfo cmd_pool_info = {
		.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
		.queueFamilyIndex = qf,
	};
	VkCommandPool pool;
	TRY(vkCreateCommandPool(device, &cmd_pool_info, NULL, &pool), "vkCreateCommandPool (oq)");
	VkCommandBufferAllocateInfo cb_info = {
		.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
		.commandPool = pool,
		.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY,
		.commandBufferCount = 1,
	};
	VkCommandBuffer cb;
	TRY(vkAllocateCommandBuffers(device, &cb_info, &cb), "vkAllocateCommandBuffers (oq)");
	VkCommandBufferBeginInfo begin = {
		.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
		.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT,
	};
	TRY(vkBeginCommandBuffer(cb, &begin), "vkBeginCommandBuffer (oq)");
	vkCmdResetQueryPool(cb, query_pool, 0, queries);
	sparse_barrier(cb, image, VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
		       VK_PIPELINE_STAGE_2_TOP_OF_PIPE_BIT, 0,
		       VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
		       VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT);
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
		.renderArea = { { 0, 0 }, { WIDTH, HEIGHT } },
		.layerCount = 1,
		.colorAttachmentCount = 1,
		.pColorAttachments = &colour,
	};
	vkCmdBeginRendering(cb, &rendering);
	vkCmdBindPipeline(cb, VK_PIPELINE_BIND_POINT_GRAPHICS, pipeline);
	vkCmdPushConstants(cb, pipeline_layout, VK_SHADER_STAGE_FRAGMENT_BIT, 0, sizeof(tri_colour),
			   tri_colour);
	VkDeviceSize zero = 0;
	vkCmdBindVertexBuffers(cb, 0, 1, &vbo, &zero);
	vkCmdBindIndexBuffer(cb, ibo, 0, VK_INDEX_TYPE_UINT32);
	vkCmdBeginQuery(cb, query_pool, 0, VK_QUERY_CONTROL_PRECISE_BIT);
	if (kind == OQ_QUERY)
		vkCmdDrawIndexed(cb, 6, 1, 0, 0, 0);
	else if (kind == OQ_COUNT)
		vkCmdDrawIndexedIndirectCount(cb, indirect, 0, counter, 0, OQ_DRAWS,
					      sizeof(VkDrawIndexedIndirectCommand));
	else
		vkCmdDrawIndexed(cb, 18, 1, 0, 0, 0);
	vkCmdEndQuery(cb, query_pool, 0);
	if (kind == OQ_QUERY) {
		vkCmdBeginQuery(cb, query_pool, 1, VK_QUERY_CONTROL_PRECISE_BIT);
		vkCmdDrawIndexed(cb, 6, 1, 18, 0, 0);
		vkCmdEndQuery(cb, query_pool, 1);
		vkCmdBeginQuery(cb, query_pool, 2, 0);
		vkCmdDrawIndexed(cb, 6, 1, 0, 0, 0);
		vkCmdEndQuery(cb, query_pool, 2);
	}
	vkCmdEndRendering(cb);
	vkCmdCopyQueryPoolResults(cb, query_pool, 0, queries, results, 0, sizeof(uint64_t),
				  VK_QUERY_RESULT_64_BIT | VK_QUERY_RESULT_WAIT_BIT);
	sparse_barrier(cb, image, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL, VK_IMAGE_LAYOUT_GENERAL,
		       VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
		       VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT, VK_PIPELINE_STAGE_2_HOST_BIT,
		       VK_ACCESS_2_HOST_READ_BIT);
	VkMemoryBarrier2 to_host = {
		.sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER_2,
		.srcStageMask = VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT,
		.srcAccessMask = VK_ACCESS_2_MEMORY_WRITE_BIT,
		.dstStageMask = VK_PIPELINE_STAGE_2_HOST_BIT,
		.dstAccessMask = VK_ACCESS_2_HOST_READ_BIT,
	};
	VkDependencyInfo dep = {
		.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO,
		.memoryBarrierCount = 1,
		.pMemoryBarriers = &to_host,
	};
	vkCmdPipelineBarrier2(cb, &dep);
	TRY(vkEndCommandBuffer(cb), "vkEndCommandBuffer (oq)");
	VkFenceCreateInfo fence_info = { .sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO };
	VkFence fence;
	TRY(vkCreateFence(device, &fence_info, NULL, &fence), "vkCreateFence (oq)");
	if (sparse_submit(device, queue, cb, fence))
		return 1;

	/* The results: query 0 counts the samples of the drawn regions
	 * exactly; query 1 (outside the frame) none; query 2 (not precise)
	 * any nonzero value. Read by the CPU and as the GPU copied them. */
	int failed = 0;
	uint64_t want = oq_samples(drawn);
	uint64_t got[3] = { 0 };
	TRY(vkGetQueryPoolResults(device, query_pool, 0, queries, sizeof(got), got, sizeof(uint64_t),
				  VK_QUERY_RESULT_64_BIT | VK_QUERY_RESULT_WAIT_BIT),
	    "vkGetQueryPoolResults");
	uint64_t *copied;
	TRY(vkMapMemory(device, results_memory, 0, VK_WHOLE_SIZE, 0, (void **)&copied),
	    "vkMapMemory (oq results)");
	for (uint32_t q = 0; q < queries; q++) {
		int right = q == 0 ? got[q] == want : q == 1 ? got[q] == 0 : got[q] != 0;
		right &= copied[q] == got[q];
		printf("gs3-vk: oq: %s: query %u: %llu samples read, %llu copied, %s %llu\n", name, q,
		       (unsigned long long)got[q], (unsigned long long)copied[q],
		       q == 2 ? "want nonzero, the precise count is" : "want",
		       (unsigned long long)(q == 1 ? 0 : want));
		failed += !right;
	}
	vkUnmapMemory(device, results_memory);

	/* The picture, every pixel. */
	uint8_t *pixels;
	TRY(vkMapMemory(device, image_memory, 0, VK_WHOLE_SIZE, 0, (void **)&pixels),
	    "vkMapMemory (oq image)");
	pixels += layout.offset;
	long wrong = 0;
	for (int y = 0; y < HEIGHT; y++)
		for (int x = 0; x < WIDTH; x++) {
			const uint8_t *want_px = (oq_region(x, y) & drawn) ? tri_expect : clear_expect;
			const uint8_t *p = &pixels[y * layout.rowPitch + x * 4];
			int same = 1;
			for (int c = 0; c < 4; c++)
				same &= abs((int)p[c] - (int)want_px[c]) <= 1;
			if (!same && wrong++ < 8)
				printf("gs3-vk: oq: %s: (%d, %d) is %u %u %u %u, not %u %u %u %u\n",
				       name, x, y, p[0], p[1], p[2], p[3], want_px[0], want_px[1],
				       want_px[2], want_px[3]);
		}
	vkUnmapMemory(device, image_memory);
	printf("gs3-vk: oq: %s: %ld of %d pixels are wrong, %llu drawn\n", name, wrong,
	       WIDTH * HEIGHT, (unsigned long long)want);
	failed += wrong != 0;
	if (failed == 0)
		printf("gs3-vk: oq: %s: the count and the picture are exact\n", name);

	vkDestroyFence(device, fence, NULL);
	vkDestroyCommandPool(device, pool, NULL);
	vkDestroyQueryPool(device, query_pool, NULL);
	vkDestroyPipeline(device, pipeline, NULL);
	vkDestroyPipelineLayout(device, pipeline_layout, NULL);
	vkDestroyShaderModule(device, vs, NULL);
	vkDestroyShaderModule(device, fs, NULL);
	VkBuffer bufs[] = { vbo, ibo, indirect, counter, results };
	VkDeviceMemory mems[] = { vbo_memory, ibo_memory, indirect_memory, counter_memory,
				  results_memory };
	for (int i = 0; i < 5; i++) {
		vkDestroyBuffer(device, bufs[i], NULL);
		vkFreeMemory(device, mems[i], NULL);
	}
	vkDestroyImageView(device, view, NULL);
	vkDestroyImage(device, image, NULL);
	vkFreeMemory(device, image_memory, NULL);
	return failed != 0;
}

/* `gs3-vk oq`: the query and count frames on a device without robustness,
 * then the robust frame on a device with it. */
static int oq_frames(VkPhysicalDevice physical, uint32_t qf)
{
	VkDevice device;
	int failed = 0;
	if (oq_device(physical, qf, 0, &device))
		return 1;
	failed += oq_frame(physical, device, qf, OQ_QUERY, OQ_LEFT);
	failed += oq_frame(physical, device, qf, OQ_COUNT, OQ_LEFT | OQ_TOP_RIGHT);
	vkDestroyDevice(device, NULL);
	if (oq_device(physical, qf, 1, &device))
		return 1;
	failed += oq_frame(physical, device, qf, OQ_ROBUST, OQ_LEFT);
	vkDestroyDevice(device, NULL);
	if (failed == 0)
		printf("gs3-vk: oq: the three occlusion frames are exact\n");
	return failed != 0;
}
