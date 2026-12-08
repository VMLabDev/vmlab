/*
 * The GL program of asahi GZ7c (hv/docs/plans/phase-asahi/GS1-GPU.md): a
 * triangle in the guest, read back. For each layout of GZ5, linear and
 * GPU-tiled, it makes an RGBA8 buffer object of 100 by 70 pixels with GBM
 * and that one modifier, imports it into EGL as an image, attaches it to an
 * FBO, clears it, and draws with one glDrawArrays two triangles of one
 * uniform colour from a vertex buffer: on the left counter-clockwise, the
 * front face, and on the right clockwise, a back face, with back faces
 * culled. It reads every pixel back with glReadPixels and checks points
 * away from the edges (GX5): inside the left triangle the triangle's
 * colour, inside the right one and outside both the clear colour.
 *
 * Mesa makes the frame a render job: a vertex job whose VDM stream holds
 * the draw, and a fragment job that clears, draws and stores. The triangle
 * is there only if the GPU model walked the vertex job's stream and drew it
 * with the translated shaders (GZ7c). Written for this repo (C1, D3); it
 * copies nothing of Mesa.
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
	printf("gz7-tri: %s failed (EGL error 0x%x, GL error 0x%x)\n", what,
	       eglGetError(), glGetError());
	return 1;
}

struct layout {
	const char *name;
	uint64_t modifier;
};

static const GLfloat clear_colour[4] = { 0.25f, 0.5f, 0.75f, 1.0f };
static const uint8_t clear_expect[4] = { 64, 128, 191, 255 };
static const GLfloat tri_colour[4] = { 1.0f, 0.0f, 0.5f, 1.0f };
static const uint8_t tri_expect[4] = { 255, 0, 128, 255 };

/* Clip-space x and y: the left triangle counter-clockwise, the right one
 * the same shape clockwise. */
static const GLfloat vertices[] = {
	-0.9f, -0.8f, -0.1f, -0.8f, -0.5f, 0.8f,
	0.1f, -0.8f, 0.5f, 0.8f, 0.9f, -0.8f,
};

static const char *vs_source =
	"attribute vec2 pos;\n"
	"void main() { gl_Position = vec4(pos, 0.0, 1.0); }\n";
static const char *fs_source =
	"precision mediump float;\n"
	"uniform vec4 colour;\n"
	"void main() { gl_FragColor = colour; }\n";

static GLuint shader(GLenum kind, const char *source)
{
	GLuint s = glCreateShader(kind);
	glShaderSource(s, 1, &source, NULL);
	glCompileShader(s);
	GLint ok = 0;
	glGetShaderiv(s, GL_COMPILE_STATUS, &ok);
	if (!ok) {
		char log[512];
		glGetShaderInfoLog(s, sizeof(log), NULL, log);
		printf("gz7-tri: the shader does not compile: %s\n", log);
		return 0;
	}
	return s;
}

/* The program of the triangles, with its vertex buffer bound. */
static GLuint program(void)
{
	GLuint vs = shader(GL_VERTEX_SHADER, vs_source);
	GLuint fs = shader(GL_FRAGMENT_SHADER, fs_source);
	if (!vs || !fs)
		return 0;
	GLuint p = glCreateProgram();
	glAttachShader(p, vs);
	glAttachShader(p, fs);
	glBindAttribLocation(p, 0, "pos");
	glLinkProgram(p);
	GLint ok = 0;
	glGetProgramiv(p, GL_LINK_STATUS, &ok);
	if (!ok) {
		printf("gz7-tri: the program does not link\n");
		return 0;
	}
	glUseProgram(p);
	glUniform4fv(glGetUniformLocation(p, "colour"), 1, tri_colour);
	GLuint vbo;
	glGenBuffers(1, &vbo);
	glBindBuffer(GL_ARRAY_BUFFER, vbo);
	glBufferData(GL_ARRAY_BUFFER, sizeof(vertices), vertices, GL_STATIC_DRAW);
	glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, 0);
	glEnableVertexAttribArray(0);
	return p;
}

/* The pixel of clip-space (x, y), as glReadPixels counts rows from the
 * bottom. */
struct point {
	const char *where;
	float x, y;
	int inside;
};

static const struct point points[] = {
	{ "inside the front triangle", -0.5f, -0.3f, 1 },
	{ "inside the front triangle", -0.5f, 0.2f, 1 },
	{ "inside the front triangle", -0.7f, -0.6f, 1 },
	{ "inside the front triangle", -0.3f, -0.6f, 1 },
	{ "inside the culled triangle", 0.5f, -0.3f, 0 },
	{ "inside the culled triangle", 0.5f, 0.2f, 0 },
	{ "outside", -0.95f, 0.9f, 0 },
	{ "outside", 0.0f, 0.0f, 0 },
	{ "outside", -0.5f, -0.95f, 0 },
	{ "outside", 0.95f, -0.95f, 0 },
	{ "outside", -0.8f, 0.6f, 0 },
};

/* One layout: the clear, the draw and the read-back. Returns the pixels that are not
 * the colour, or -1 when a step fails. */
static long draw_and_read(EGLDisplay display, struct gbm_device *gbm,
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
	printf("gz7-tri: %s: modifier 0x%llx, stride %u\n", l->name,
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
	glClearColor(clear_colour[0], clear_colour[1], clear_colour[2], clear_colour[3]);
	glClear(GL_COLOR_BUFFER_BIT);
	glEnable(GL_CULL_FACE);
	glCullFace(GL_BACK);
	glFrontFace(GL_CCW);
	glDrawArrays(GL_TRIANGLES, 0, 6);
	static uint8_t pixels[WIDTH * HEIGHT * 4];
	for (size_t i = 0; i < sizeof(pixels); i++)
		pixels[i] = 0x5a;
	glReadPixels(0, 0, WIDTH, HEIGHT, GL_RGBA, GL_UNSIGNED_BYTE, pixels);
	if (glGetError() != GL_NO_ERROR) {
		fail("glReadPixels");
		goto out;
	}
	wrong = 0;
	for (unsigned i = 0; i < sizeof(points) / sizeof(points[0]); i++) {
		const struct point *pt = &points[i];
		int x = (int)((pt->x + 1.0f) / 2.0f * WIDTH);
		int y = (int)((pt->y + 1.0f) / 2.0f * HEIGHT);
		const uint8_t *want = pt->inside ? tri_expect : clear_expect;
		const uint8_t *p = &pixels[(y * WIDTH + x) * 4];
		int same = 1;
		for (int c = 0; c < 4; c++)
			same &= abs((int)p[c] - (int)want[c]) <= 1;
		if (!same) {
			wrong++;
			printf("gz7-tri: %s: (%d, %d) %s is %u %u %u %u, not %u %u %u %u\n",
			       l->name, x, y, pt->where, p[0], p[1], p[2], p[3], want[0], want[1],
			       want[2], want[3]);
		}
	}
	long drawn = 0;
	for (int i = 0; i < WIDTH * HEIGHT; i++)
		drawn += abs((int)pixels[4 * i] - tri_expect[0]) <= 1 &&
			 abs((int)pixels[4 * i + 1] - tri_expect[1]) <= 1 &&
			 abs((int)pixels[4 * i + 2] - tri_expect[2]) <= 1;
	printf("gz7-tri: %s: %ld of %u points are wrong, %ld pixels are the triangle's colour\n",
	       l->name, wrong, (unsigned)(sizeof(points) / sizeof(points[0])), drawn);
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
	printf("gz7-tri: GL_RENDERER %s\n", (const char *)glGetString(GL_RENDERER));

	if (!program())
		return fail("the program");
	const struct layout layouts[] = {
		{ "linear", DRM_FORMAT_MOD_LINEAR },
		{ "gpu-tiled", DRM_FORMAT_MOD_APPLE_GPU_TILED },
	};
	int status = 0;
	for (unsigned i = 0; i < sizeof(layouts) / sizeof(layouts[0]); i++) {
		long wrong = draw_and_read(display, gbm, &layouts[i]);
		if (wrong != 0)
			status = 1;
		else
			printf("gz7-tri: %s: the triangle is drawn and the back face culled\n", layouts[i].name);
	}

	eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
	eglDestroyContext(display, context);
	eglTerminate(display);
	gbm_device_destroy(gbm);
	close(node);
	printf("gz7-tri: done\n");
	return status;
}
