/*
 * The GL program of asahi GZ6 (hv/docs/plans/phase-asahi/GS1-GPU.md): a
 * clear in the guest, read back. For each layout of GZ5, linear and
 * GPU-tiled, it makes an RGBA8 buffer object of 100 by 70 pixels with GBM
 * on the render node, with that one modifier, imports it into EGL as an
 * image (EGL_EXT_image_dma_buf_import_modifiers), attaches the image's
 * texture to an FBO, clears it with glClear and reads every pixel back with
 * glReadPixels. The size leaves partial tiles on the right and at the
 * bottom of the GPU-tiled layout. Each layout clears to its own colour.
 *
 * Mesa makes the frame a render job whose background program clears the
 * tile and whose end-of-tile program stores it; glReadPixels waits for the
 * job and reads the buffer (Mesa detiles a GPU-tiled one on the CPU). The
 * colour is right only if the GPU model ran the background program.
 * Written for this repo (C1, D3); it copies nothing of Mesa.
 */
#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES2/gl2.h>
#include <GLES2/gl2ext.h>
#include <fcntl.h>
#include <gbm.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>

#include "drm-uapi/drm_fourcc.h"

#ifndef EGL_PLATFORM_SURFACELESS_MESA
#define EGL_PLATFORM_SURFACELESS_MESA 0x31DD
#endif
#ifndef EGL_NO_CONFIG_KHR
#define EGL_NO_CONFIG_KHR ((EGLConfig)0)
#endif

#define WIDTH 100
#define HEIGHT 70

static int fail(const char *what)
{
	printf("gz6-clear: %s failed (EGL error 0x%x, GL error 0x%x)\n", what,
	       eglGetError(), glGetError());
	return 1;
}

struct layout {
	const char *name;
	uint64_t modifier;
	GLfloat colour[4];
	uint8_t expect[4];
};

/* One layout: the clear and the read-back. Returns the pixels that are not
 * the colour, or -1 when a step fails. */
static long clear_and_read(EGLDisplay display, struct gbm_device *gbm,
			   const struct layout *l)
{
	PFNEGLCREATEIMAGEKHRPROC create_image =
		(PFNEGLCREATEIMAGEKHRPROC)eglGetProcAddress("eglCreateImageKHR");
	PFNEGLDESTROYIMAGEKHRPROC destroy_image =
		(PFNEGLDESTROYIMAGEKHRPROC)eglGetProcAddress("eglDestroyImageKHR");
	PFNGLEGLIMAGETARGETTEXTURE2DOESPROC target_texture =
		(PFNGLEGLIMAGETARGETTEXTURE2DOESPROC)eglGetProcAddress(
			"glEGLImageTargetTexture2DOES");
	if (!create_image || !destroy_image || !target_texture)
		return fail("the EGL image entry points"), -1;

	struct gbm_bo *bo = gbm_bo_create_with_modifiers2(
		gbm, WIDTH, HEIGHT, GBM_FORMAT_ABGR8888, &l->modifier, 1,
		GBM_BO_USE_RENDERING);
	if (!bo)
		return fail("gbm_bo_create_with_modifiers2"), -1;
	uint64_t modifier = gbm_bo_get_modifier(bo);
	int fd = gbm_bo_get_fd(bo);
	printf("gz6-clear: %s: modifier 0x%llx, stride %u\n", l->name,
	       (unsigned long long)modifier, gbm_bo_get_stride(bo));
	if (modifier != l->modifier || fd < 0) {
		gbm_bo_destroy(bo);
		return fail("the buffer's modifier"), -1;
	}
	const EGLint attributes[] = {
		EGL_WIDTH, WIDTH,
		EGL_HEIGHT, HEIGHT,
		EGL_LINUX_DRM_FOURCC_EXT, GBM_FORMAT_ABGR8888,
		EGL_DMA_BUF_PLANE0_FD_EXT, fd,
		EGL_DMA_BUF_PLANE0_OFFSET_EXT, (EGLint)gbm_bo_get_offset(bo, 0),
		EGL_DMA_BUF_PLANE0_PITCH_EXT, (EGLint)gbm_bo_get_stride(bo),
		EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT, (EGLint)(modifier & 0xffffffff),
		EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT, (EGLint)(modifier >> 32),
		EGL_NONE,
	};
	EGLImageKHR image = create_image(display, EGL_NO_CONTEXT, EGL_LINUX_DMA_BUF_EXT,
					 NULL, attributes);
	close(fd);
	if (image == EGL_NO_IMAGE_KHR) {
		gbm_bo_destroy(bo);
		return fail("eglCreateImageKHR"), -1;
	}

	long wrong = -1;
	GLuint texture, framebuffer;
	glGenTextures(1, &texture);
	glBindTexture(GL_TEXTURE_2D, texture);
	target_texture(GL_TEXTURE_2D, image);
	glGenFramebuffers(1, &framebuffer);
	glBindFramebuffer(GL_FRAMEBUFFER, framebuffer);
	glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, texture, 0);
	if (glCheckFramebufferStatus(GL_FRAMEBUFFER) != GL_FRAMEBUFFER_COMPLETE) {
		fail("the framebuffer");
		goto out;
	}
	glViewport(0, 0, WIDTH, HEIGHT);
	glClearColor(l->colour[0], l->colour[1], l->colour[2], l->colour[3]);
	glClear(GL_COLOR_BUFFER_BIT);
	static uint8_t pixels[WIDTH * HEIGHT * 4];
	for (size_t i = 0; i < sizeof(pixels); i++)
		pixels[i] = 0x5a;
	glReadPixels(0, 0, WIDTH, HEIGHT, GL_RGBA, GL_UNSIGNED_BYTE, pixels);
	if (glGetError() != GL_NO_ERROR) {
		fail("glReadPixels");
		goto out;
	}
	wrong = 0;
	for (int y = 0; y < HEIGHT; y++) {
		for (int x = 0; x < WIDTH; x++) {
			const uint8_t *p = &pixels[(y * WIDTH + x) * 4];
			int same = 1;
			for (int c = 0; c < 4; c++)
				same &= abs((int)p[c] - (int)l->expect[c]) <= 1;
			if (!same && wrong++ == 0)
				printf("gz6-clear: %s: the first wrong pixel is (%d, %d): %u %u %u %u\n",
				       l->name, x, y, p[0], p[1], p[2], p[3]);
		}
	}
	printf("gz6-clear: %s: %ld of %d pixels are not %u %u %u %u\n", l->name, wrong,
	       WIDTH * HEIGHT, l->expect[0], l->expect[1], l->expect[2], l->expect[3]);
out:
	glBindFramebuffer(GL_FRAMEBUFFER, 0);
	glDeleteFramebuffers(1, &framebuffer);
	glDeleteTextures(1, &texture);
	destroy_image(display, image);
	gbm_bo_destroy(bo);
	return wrong;
}

int main(void)
{
	int node = open("/dev/dri/renderD128", O_RDWR | O_CLOEXEC);
	if (node < 0)
		return fail("open /dev/dri/renderD128");
	struct gbm_device *gbm = gbm_create_device(node);
	if (!gbm)
		return fail("gbm_create_device");
	PFNEGLGETPLATFORMDISPLAYEXTPROC get_display =
		(PFNEGLGETPLATFORMDISPLAYEXTPROC)eglGetProcAddress("eglGetPlatformDisplayEXT");
	if (!get_display)
		return fail("eglGetPlatformDisplayEXT");
	EGLDisplay display = get_display(EGL_PLATFORM_SURFACELESS_MESA, EGL_DEFAULT_DISPLAY, NULL);
	EGLint major, minor;
	if (display == EGL_NO_DISPLAY || !eglInitialize(display, &major, &minor))
		return fail("eglInitialize");
	if (!eglBindAPI(EGL_OPENGL_ES_API))
		return fail("eglBindAPI");
	const EGLint attributes[] = { EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE };
	EGLContext context = eglCreateContext(display, EGL_NO_CONFIG_KHR, EGL_NO_CONTEXT, attributes);
	if (context == EGL_NO_CONTEXT)
		return fail("eglCreateContext");
	if (!eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, context))
		return fail("eglMakeCurrent");
	printf("gz6-clear: GL_RENDERER %s\n", (const char *)glGetString(GL_RENDERER));

	const struct layout layouts[] = {
		{ "linear", DRM_FORMAT_MOD_LINEAR, { 0.25f, 0.5f, 0.75f, 1.0f }, { 64, 128, 191, 255 } },
		{ "gpu-tiled", DRM_FORMAT_MOD_APPLE_GPU_TILED, { 1.0f, 0.0f, 0.5f, 0.25f },
		  { 255, 0, 128, 64 } },
	};
	int status = 0;
	for (unsigned i = 0; i < sizeof(layouts) / sizeof(layouts[0]); i++) {
		long wrong = clear_and_read(display, gbm, &layouts[i]);
		if (wrong != 0)
			status = 1;
		else
			printf("gz6-clear: %s: every pixel is the clear colour\n", layouts[i].name);
	}

	eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
	eglDestroyContext(display, context);
	eglTerminate(display);
	gbm_device_destroy(gbm);
	close(node);
	printf("gz6-clear: done\n");
	return status;
}
