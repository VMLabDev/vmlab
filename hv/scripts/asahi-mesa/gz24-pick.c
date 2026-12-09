/*
 * The GL program of asahi GZ24 (hv/docs/plans/phase-asahi/GS1-GPU.md, row
 * GZ24, the seam on the GL driver): an array of samplers indexed by a
 * uniform. It makes an RGBA8 buffer object of 128 by 64 pixels with GBM in
 * the linear layout, imports it into EGL as an image, attaches it to an
 * FBO, and draws two frames of eight quads of 32 by 32 in an OpenGL ES 3.2
 * context. The fragment shader samples `ts[pick]`, an array of eight
 * sampler2D bound to eight texture units, each unit a 4 by 4 RGBA8 texture
 * of one colour, and `pick` is a uniform the program sets before each
 * draw: GLSL ES 3.20 allows an index that is dynamically uniform. The two
 * frames pick in two orders. Every pixel at least a pixel from a quad's
 * edges is checked with glReadPixels against the colour of the texture its
 * quad picked (GX5). Lossless compression is turned off
 * (ASAHI_MESA_DEBUG=nocompress), as for gz10-tex.
 *
 * Mesa's GL driver reaches an element of a sampler array at an index it
 * cannot fold through the texture table in memory, at an offset computed
 * from the index: the textures are there only if the GPU model found the
 * descriptor at that offset (GD18). Written for this repo (C1, D3); it
 * copies nothing of Mesa.
 */
#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES3/gl32.h>
#include <GLES2/gl2ext.h>
#include <fcntl.h>
#include <gbm.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#include "drm-uapi/drm_fourcc.h"

#ifndef EGL_PLATFORM_SURFACELESS_MESA
#define EGL_PLATFORM_SURFACELESS_MESA 0x31DD
#endif
#ifndef EGL_NO_CONFIG_KHR
#define EGL_NO_CONFIG_KHR ((EGLConfig)0)
#endif

#define WIDTH 128
#define HEIGHT 64
#define QUAD 32
#define QUADS 8
#define TEXTURES 8
#define TEX 4

static int fail(const char *what)
{
	printf("gz24-pick: %s failed (EGL error 0x%x, GL error 0x%x)\n", what, eglGetError(),
	       glGetError());
	return 1;
}

static const char *vs_source = "#version 320 es\n"
			       "in vec2 pos;\n"
			       "void main() { gl_Position = vec4(pos, 0.0, 1.0); }\n";
static const char *fs_source = "#version 320 es\n"
			       "precision highp float;\n"
			       "uniform highp sampler2D ts[8];\n"
			       "uniform int pick;\n"
			       "out vec4 o;\n"
			       "void main() { o = texture(ts[pick], gl_FragCoord.xy / 64.0); }\n";

/* The colour of texture t. */
static void colour(int t, uint8_t out[4])
{
	out[0] = (uint8_t)(20 + t * 30);
	out[1] = (uint8_t)(230 - t * 25);
	out[2] = (uint8_t)((t * 97) & 255);
	out[3] = 255;
}

/* The texture quad q picks in frame f (1 or 2). */
static int picked(int f, int q)
{
	return f == 1 ? (q * 3 + 1) % TEXTURES : (TEXTURES - 1 - q + 2 * (q & 1)) % TEXTURES;
}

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
		printf("gz24-pick: the shader does not compile: %s\n", log);
		return 0;
	}
	return s;
}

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
		printf("gz24-pick: the program does not link\n");
		return 0;
	}
	return p;
}

/* Quad q: column q % 4, row q / 4, rows from the bottom. */
static void quad_rect(int q, int *x0, int *y0)
{
	*x0 = QUAD * (q % 4);
	*y0 = QUAD * (q / 4);
}

static int textures(GLuint prog)
{
	GLuint tex[TEXTURES];
	glGenTextures(TEXTURES, tex);
	GLint units[TEXTURES];
	for (int t = 0; t < TEXTURES; t++) {
		static uint8_t texels[TEX * TEX * 4];
		for (int i = 0; i < TEX * TEX; i++)
			colour(t, &texels[i * 4]);
		glActiveTexture(GL_TEXTURE0 + t);
		glBindTexture(GL_TEXTURE_2D, tex[t]);
		glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
		glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
		glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
		glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
		glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA, TEX, TEX, 0, GL_RGBA, GL_UNSIGNED_BYTE,
			     texels);
		units[t] = t;
	}
	glUseProgram(prog);
	glUniform1iv(glGetUniformLocation(prog, "ts"), TEXTURES, units);
	return glGetError() == GL_NO_ERROR;
}

static void draw_frame(GLuint prog, int f)
{
	glClearColor(0.0f, 0.0f, 0.0f, 1.0f);
	glClear(GL_COLOR_BUFFER_BIT);
	glUseProgram(prog);
	GLint pick = glGetUniformLocation(prog, "pick");
	for (int q = 0; q < QUADS; q++) {
		glUniform1i(pick, picked(f, q));
		glDrawArrays(GL_TRIANGLES, 6 * q, 6);
	}
}

/* Every pixel at least a pixel inside a quad. */
static long check_frame(const uint8_t *pixels, int f, long *count)
{
	long wrong = 0;
	for (int q = 0; q < QUADS; q++) {
		int x0, y0;
		quad_rect(q, &x0, &y0);
		uint8_t want[4];
		colour(picked(f, q), want);
		for (int y = y0 + 1; y < y0 + QUAD - 1; y++)
			for (int x = x0 + 1; x < x0 + QUAD - 1; x++) {
				const uint8_t *p = &pixels[(y * WIDTH + x) * 4];
				int same = 1;
				for (int c = 0; c < 4; c++)
					same &= abs((int)p[c] - (int)want[c]) <= 1;
				(*count)++;
				if (same)
					continue;
				if (wrong < 12)
					printf("gz24-pick: frame %d: (%d, %d) of quad %d is %u %u %u %u, not %u %u %u %u\n",
					       f, x, y, q, p[0], p[1], p[2], p[3], want[0], want[1],
					       want[2], want[3]);
				wrong++;
			}
	}
	return wrong;
}

static long frames(EGLDisplay display, struct gbm_device *gbm, GLuint prog)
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
	uint64_t linear = DRM_FORMAT_MOD_LINEAR;
	struct gbm_bo *bo = gbm_bo_create_with_modifiers2(
		gbm, WIDTH, HEIGHT, GBM_FORMAT_ABGR8888, &linear, 1, GBM_BO_USE_RENDERING);
	if (!bo)
		return fail("gbm_bo_create_with_modifiers2"), -1;
	uint64_t modifier = gbm_bo_get_modifier(bo);
	int fd = gbm_bo_get_fd(bo);
	if (modifier != linear || fd < 0) {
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
	GLuint target, framebuffer;
	glGenTextures(1, &target);
	glActiveTexture(GL_TEXTURE0 + TEXTURES);
	glBindTexture(GL_TEXTURE_2D, target);
	target_texture(GL_TEXTURE_2D, image);
	glGenFramebuffers(1, &framebuffer);
	glBindFramebuffer(GL_FRAMEBUFFER, framebuffer);
	glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, target, 0);
	if (glCheckFramebufferStatus(GL_FRAMEBUFFER) != GL_FRAMEBUFFER_COMPLETE) {
		fail("the framebuffer");
		goto out;
	}
	glViewport(0, 0, WIDTH, HEIGHT);
	static uint8_t pixels[WIDTH * HEIGHT * 4];
	wrong = 0;
	for (int f = 1; f <= 2; f++) {
		draw_frame(prog, f);
		memset(pixels, 0x5a, sizeof(pixels));
		glReadPixels(0, 0, WIDTH, HEIGHT, GL_RGBA, GL_UNSIGNED_BYTE, pixels);
		if (glGetError() != GL_NO_ERROR) {
			fail("glReadPixels");
			wrong = -1;
			goto out;
		}
		long count = 0;
		long bad = check_frame(pixels, f, &count);
		printf("gz24-pick: frame %d: %ld of %ld pixels are wrong\n", f, bad, count);
		wrong += bad;
	}
out:
	glBindFramebuffer(GL_FRAMEBUFFER, 0);
	glDeleteFramebuffers(1, &framebuffer);
	glDeleteTextures(1, &target);
	destroy_image(display, image);
	gbm_bo_destroy(bo);
	return wrong;
}

int main(void)
{
	/* Before Mesa reads its options at the screen's creation. */
	setenv("ASAHI_MESA_DEBUG", "nocompress", 1);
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
	const EGLint attributes[] = { EGL_CONTEXT_MAJOR_VERSION, 3, EGL_CONTEXT_MINOR_VERSION, 2,
				      EGL_NONE };
	EGLContext context = eglCreateContext(display, EGL_NO_CONFIG_KHR, EGL_NO_CONTEXT, attributes);
	if (context == EGL_NO_CONTEXT)
		return fail("eglCreateContext (OpenGL ES 3.2)");
	if (!eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, context))
		return fail("eglMakeCurrent");
	printf("gz24-pick: GL_RENDERER %s, GL_VERSION %s\n", (const char *)glGetString(GL_RENDERER),
	       (const char *)glGetString(GL_VERSION));

	GLuint prog = program();
	if (!prog)
		return fail("the program");
	static GLfloat vertices[QUADS * 12];
	for (int q = 0; q < QUADS; q++) {
		int x0, y0;
		quad_rect(q, &x0, &y0);
		GLfloat a = 2.0f * x0 / WIDTH - 1.0f, b = 2.0f * y0 / HEIGHT - 1.0f;
		GLfloat c = 2.0f * (x0 + QUAD) / WIDTH - 1.0f, d = 2.0f * (y0 + QUAD) / HEIGHT - 1.0f;
		const GLfloat v[12] = { a, b, c, b, c, d, a, b, c, d, a, d };
		memcpy(&vertices[12 * q], v, sizeof(v));
	}
	GLuint vao, vbo;
	glGenVertexArrays(1, &vao);
	glBindVertexArray(vao);
	glGenBuffers(1, &vbo);
	glBindBuffer(GL_ARRAY_BUFFER, vbo);
	glBufferData(GL_ARRAY_BUFFER, sizeof(vertices), vertices, GL_STATIC_DRAW);
	glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, 0);
	glEnableVertexAttribArray(0);
	if (!textures(prog))
		return fail("the textures");

	long wrong = frames(display, gbm, prog);
	if (wrong == 0)
		printf("gz24-pick: every quad shows the texture its uniform picked, in both frames\n");

	eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
	eglDestroyContext(display, context);
	eglTerminate(display);
	gbm_device_destroy(gbm);
	close(node);
	printf("gz24-pick: done\n");
	return wrong == 0 ? 0 : 1;
}
