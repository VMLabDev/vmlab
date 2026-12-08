/*
 * The GL program of asahi GZ9c (hv/docs/plans/phase-asahi/GS1-GPU.md, row
 * GZ9, and GZ9-REPORT.md, GZ9c): blending, depth and flat varyings in the
 * guest, read back. It makes an RGBA8 buffer object of 128 by 64 pixels
 * with GBM in the linear layout, imports it into EGL as an image, attaches
 * it to an FBO with a 32-bit float depth renderbuffer, and draws five
 * frames with an OpenGL ES 3.0 context:
 *
 * 1. "clear": the colour and the depth (to 0.5) cleared and nothing drawn,
 *    then glFinish: a render job with no draws that stores the depth buffer.
 * 2. "loaded depth": only the colour cleared, so the depth buffer of frame
 *    1 is loaded; a quad at depth 0.75 on the left fails the test (Less)
 *    and one at 0.25 on the right passes.
 * 3. "blend": the depth cleared to 1.0; one draw of two overlapping
 *    triangles of smooth colours at depth 0.25, the second blended over the
 *    first (SRC_ALPHA, ONE_MINUS_SRC_ALPHA), and a second draw of a third
 *    triangle at 0.75 over them and beside them, under LessOrEqual with
 *    depth writes. Every pixel whose centre is at least a pixel from each
 *    edge (GX5) is checked against a reference computed here: the
 *    barycentric colour at the centre, each blend rounded to 8 bits, the
 *    depth test.
 * 4. "flat": two triangles whose vertices are three colours, through a
 *    `flat` varying: each is the colour of its last vertex, GL's provoking
 *    vertex.
 * 5. "depth bias": a quad over the frame at depth 0.5, then three quads at
 *    0.5 + 64 r (r = 2^-24, the resolvable difference at 0.5) under Less,
 *    each with glPolygonOffset(0, u): u = -48, -16 and -96. Mesa's GL driver
 *    writes the hardware's bias as 2u (`agx_upload_depth_bias`), which the
 *    hardware applies as 2u r to a float depth buffer (as Mesa's Vulkan
 *    driver takes its constant factor, `hk_depth_bias_factor`): -96 r and
 *    -192 r pass, -32 r does not.
 *
 * Lossless compression stays on: the depth renderbuffer is compressed if
 * Mesa makes it so (F5 of GZ9b), which the GPU model loads and stores with
 * its metadata. It reads every pixel back with glReadPixels after each
 * frame.
 *
 * Written for this repo (C1, D3); it copies nothing of Mesa.
 */
#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES3/gl3.h>
#include <GLES2/gl2ext.h>
#include <fcntl.h>
#include <gbm.h>
#include <math.h>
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

static int fail(const char *what)
{
	printf("gz9-blend: %s failed (EGL error 0x%x, GL error 0x%x)\n", what,
	       eglGetError(), glGetError());
	return 1;
}

static const char *vs_smooth =
	"#version 300 es\n"
	"layout(location = 0) in vec3 pos;\n"
	"layout(location = 1) in vec4 colour;\n"
	"out vec4 v_colour;\n"
	"void main() { v_colour = colour; gl_Position = vec4(pos, 1.0); }\n";
static const char *fs_smooth =
	"#version 300 es\n"
	"precision highp float;\n"
	"in vec4 v_colour;\n"
	"out vec4 o;\n"
	"void main() { o = v_colour; }\n";
static const char *vs_flat =
	"#version 300 es\n"
	"layout(location = 0) in vec3 pos;\n"
	"layout(location = 1) in vec4 colour;\n"
	"flat out vec4 v_colour;\n"
	"void main() { v_colour = colour; gl_Position = vec4(pos, 1.0); }\n";
static const char *fs_flat =
	"#version 300 es\n"
	"precision highp float;\n"
	"flat in vec4 v_colour;\n"
	"out vec4 o;\n"
	"void main() { o = v_colour; }\n";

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
		printf("gz9-blend: the shader does not compile: %s\n", log);
		return 0;
	}
	return s;
}

static GLuint program(const char *vs_source, const char *fs_source)
{
	GLuint vs = shader(GL_VERTEX_SHADER, vs_source);
	GLuint fs = shader(GL_FRAGMENT_SHADER, fs_source);
	if (!vs || !fs)
		return 0;
	GLuint p = glCreateProgram();
	glAttachShader(p, vs);
	glAttachShader(p, fs);
	glLinkProgram(p);
	GLint ok = 0;
	glGetProgramiv(p, GL_LINK_STATUS, &ok);
	if (!ok) {
		printf("gz9-blend: the program does not link\n");
		return 0;
	}
	return p;
}

/* A vertex: clip-space x, y, z (w is 1) and a colour. */
struct vertex {
	float x, y, z;
	float c[4];
};

static GLuint vbo;

/* Draw `n` vertices as triangles with the program `p`. */
static void draw(GLuint p, const struct vertex *v, int n)
{
	glUseProgram(p);
	glBindBuffer(GL_ARRAY_BUFFER, vbo);
	glBufferData(GL_ARRAY_BUFFER, (GLsizeiptr)(n * sizeof(*v)), v, GL_STREAM_DRAW);
	glVertexAttribPointer(0, 3, GL_FLOAT, GL_FALSE, sizeof(*v), (void *)0);
	glVertexAttribPointer(1, 4, GL_FLOAT, GL_FALSE, sizeof(*v), (void *)(3 * sizeof(float)));
	glEnableVertexAttribArray(0);
	glEnableVertexAttribArray(1);
	glDrawArrays(GL_TRIANGLES, 0, n);
}

/* A quad of clip-space x from x0 to x1, over the frame's height, at clip z
 * `z`, of one colour: two triangles into `v`. */
static void quad(struct vertex *v, float x0, float x1, float z, const float c[4])
{
	const float xy[6][2] = {
		{ x0, -1 }, { x1, -1 }, { x1, 1 }, { x0, -1 }, { x1, 1 }, { x0, 1 },
	};
	for (int i = 0; i < 6; i++) {
		v[i].x = xy[i][0];
		v[i].y = xy[i][1];
		v[i].z = z;
		memcpy(v[i].c, c, sizeof(v[i].c));
	}
}

/* The window position of a vertex, and the barycentric weights of the
 * pixel centre (px, py) in triangle t, or 0 when the centre is not at
 * least a pixel from each edge, inside or outside (GX5): 1 inside, -1
 * outside. */
static int cover(const struct vertex *t, int px, int py, double w[3])
{
	double x[3], y[3];
	for (int i = 0; i < 3; i++) {
		x[i] = (t[i].x + 1.0) / 2.0 * WIDTH;
		y[i] = (t[i].y + 1.0) / 2.0 * HEIGHT;
	}
	double cx = px + 0.5, cy = py + 0.5;
	double area = (x[1] - x[0]) * (y[2] - y[0]) - (y[1] - y[0]) * (x[2] - x[0]);
	int inside = 1;
	for (int i = 0; i < 3; i++) {
		int a = (i + 1) % 3, b = (i + 2) % 3;
		/* The signed area of the centre with the edge opposite vertex i. */
		double e = (x[b] - x[a]) * (cy - y[a]) - (y[b] - y[a]) * (cx - x[a]);
		double len = hypot(x[b] - x[a], y[b] - y[a]);
		double dist = e / len * (area > 0 ? 1 : -1);
		if (fabs(dist) < 1.0)
			return 0;
		if (dist < 0)
			inside = 0;
		w[i] = e / area;
	}
	return inside ? 1 : -1;
}

static int near(const uint8_t *p, const uint8_t want[4], int steps)
{
	for (int c = 0; c < 4; c++)
		if (abs((int)p[c] - (int)want[c]) > steps)
			return 0;
	return 1;
}

static uint8_t pixels[WIDTH * HEIGHT * 4];

static int read_back(void)
{
	memset(pixels, 0x5a, sizeof(pixels));
	glReadPixels(0, 0, WIDTH, HEIGHT, GL_RGBA, GL_UNSIGNED_BYTE, pixels);
	return glGetError() == GL_NO_ERROR;
}

static int report(const char *frame, int wrong, int count, int x, int y, const uint8_t want[4])
{
	if (wrong) {
		const uint8_t *p = &pixels[(y * WIDTH + x) * 4];
		printf("gz9-blend: %s: the first wrong pixel (%d, %d) is %u %u %u %u, not %u %u %u %u\n",
		       frame, x, y, p[0], p[1], p[2], p[3], want[0], want[1], want[2], want[3]);
	}
	printf("gz9-blend: %s: %d of %d points are wrong\n", frame, wrong, count);
	return wrong;
}

static uint8_t to8(double v)
{
	if (v < 0)
		v = 0;
	if (v > 1)
		v = 1;
	return (uint8_t)lround(v * 255.0);
}

static const float black[4] = { 0, 0, 0, 1 };
static const uint8_t black8[4] = { 0, 0, 0, 255 };

/* Frames 1 and 2: the depth stored by a job with no draws, then loaded. */
static int loaded_depth(GLuint smooth)
{
	glDisable(GL_BLEND);
	glDisable(GL_DEPTH_TEST);
	glDepthMask(GL_TRUE);
	glClearColor(0.0f, 0.0f, 0.0f, 1.0f);
	glClearDepthf(0.5f);
	glClear(GL_COLOR_BUFFER_BIT | GL_DEPTH_BUFFER_BIT);
	glFinish();
	printf("gz9-blend: clear: the depth is cleared to 0.5 and nothing drawn\n");

	glClear(GL_COLOR_BUFFER_BIT);
	glEnable(GL_DEPTH_TEST);
	glDepthFunc(GL_LESS);
	static const float green[4] = { 0, 1, 0, 1 }, blue[4] = { 0, 0, 1, 1 };
	struct vertex v[12];
	quad(v, -1, 0, 0.5f, green);
	quad(v + 6, 0, 1, -0.5f, blue);
	draw(smooth, v, 12);
	if (!read_back())
		return fail("glReadPixels"), -1;
	static const uint8_t blue8[4] = { 0, 0, 255, 255 };
	int wrong = 0, count = 0, fx = 0, fy = 0;
	const uint8_t *fw = black8;
	for (int y = 2; y < HEIGHT - 2; y += 3)
		for (int x = 2; x < WIDTH - 2; x += 3) {
			if (x >= WIDTH / 2 - 2 && x <= WIDTH / 2 + 2)
				continue;
			const uint8_t *want = x < WIDTH / 2 ? black8 : blue8;
			count++;
			if (!near(&pixels[(y * WIDTH + x) * 4], want, 1) && !wrong++) {
				fx = x;
				fy = y;
				fw = want;
			}
		}
	return report("loaded depth", wrong, count, fx, fy, fw);
}

/* Frame 3: the triangles of smooth colours, blended and depth-tested. */
static const struct vertex tris[9] = {
	{ -0.9f, -0.8f, -0.5f, { 1, 0, 0, 0.6f } },
	{ 0.2f, -0.8f, -0.5f, { 0, 1, 0, 0.6f } },
	{ -0.35f, 0.8f, -0.5f, { 0, 0, 1, 0.6f } },
	{ -0.5f, -0.6f, -0.5f, { 1, 1, 0, 0.5f } },
	{ 0.6f, -0.6f, -0.5f, { 0, 1, 1, 0.5f } },
	{ 0.05f, 0.9f, -0.5f, { 1, 0, 1, 0.5f } },
	{ -0.2f, -0.95f, 0.5f, { 0.9f, 0.5f, 0.1f, 0.7f } },
	{ 0.95f, -0.95f, 0.5f, { 0.1f, 0.9f, 0.5f, 0.7f } },
	{ 0.4f, 0.6f, 0.5f, { 0.5f, 0.1f, 0.9f, 0.7f } },
};
static const float clear3[4] = { 0.1f, 0.2f, 0.3f, 1.0f };

static int blend(GLuint smooth)
{
	glClearColor(clear3[0], clear3[1], clear3[2], clear3[3]);
	glClearDepthf(1.0f);
	glClear(GL_COLOR_BUFFER_BIT | GL_DEPTH_BUFFER_BIT);
	glEnable(GL_DEPTH_TEST);
	glDepthFunc(GL_LEQUAL);
	glDepthMask(GL_TRUE);
	glEnable(GL_BLEND);
	glBlendFunc(GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA);
	draw(smooth, tris, 6);
	draw(smooth, tris + 6, 3);
	glDisable(GL_BLEND);
	if (!read_back())
		return fail("glReadPixels"), -1;
	int wrong = 0, count = 0, fx = 0, fy = 0;
	uint8_t fw[4] = { 0 };
	for (int y = 0; y < HEIGHT; y++)
		for (int x = 0; x < WIDTH; x++) {
			uint8_t dst[4];
			for (int c = 0; c < 4; c++)
				dst[c] = to8(clear3[c]);
			double depth = 1.0;
			int known = 1;
			for (int t = 0; t < 3 && known; t++) {
				double w[3];
				int in = cover(&tris[3 * t], x, y, w);
				if (in == 0) {
					known = 0;
					break;
				}
				if (in < 0)
					continue;
				double z = 0.5 + 0.5 * tris[3 * t].z;
				if (!(z <= depth))
					continue;
				depth = z;
				double src[4] = { 0 };
				for (int i = 0; i < 3; i++)
					for (int c = 0; c < 4; c++)
						src[c] += w[i] * tris[3 * t + i].c[c];
				double a = src[3];
				for (int c = 0; c < 4; c++)
					dst[c] = to8(src[c] * a + dst[c] / 255.0 * (1.0 - a));
			}
			if (!known)
				continue;
			count++;
			if (!near(&pixels[(y * WIDTH + x) * 4], dst, 2) && !wrong++) {
				fx = x;
				fy = y;
				memcpy(fw, dst, 4);
			}
		}
	return report("blend", wrong, count, fx, fy, fw);
}

/* Frame 4: flat varyings take the last vertex. */
static const struct vertex flats[6] = {
	{ -0.9f, -0.8f, 0, { 1, 0, 0, 1 } },
	{ -0.1f, -0.8f, 0, { 0, 1, 0, 1 } },
	{ -0.5f, 0.8f, 0, { 0, 0, 1, 1 } },
	{ 0.1f, -0.8f, 0, { 1, 1, 0, 1 } },
	{ 0.9f, -0.8f, 0, { 0, 1, 1, 1 } },
	{ 0.5f, 0.8f, 0, { 1, 0, 1, 1 } },
};

static int flat(GLuint flat_program)
{
	glDisable(GL_DEPTH_TEST);
	glClearColor(0, 0, 0, 1);
	glClear(GL_COLOR_BUFFER_BIT);
	draw(flat_program, flats, 6);
	if (!read_back())
		return fail("glReadPixels"), -1;
	int wrong = 0, count = 0, fx = 0, fy = 0;
	uint8_t fw[4] = { 0 };
	for (int y = 0; y < HEIGHT; y++)
		for (int x = 0; x < WIDTH; x++) {
			uint8_t want[4];
			memcpy(want, black8, 4);
			int known = 1;
			for (int t = 0; t < 2; t++) {
				double w[3];
				int in = cover(&flats[3 * t], x, y, w);
				if (in == 0)
					known = 0;
				if (in > 0)
					for (int c = 0; c < 4; c++)
						want[c] = to8(flats[3 * t + 2].c[c]);
			}
			if (!known)
				continue;
			count++;
			if (!near(&pixels[(y * WIDTH + x) * 4], want, 1) && !wrong++) {
				fx = x;
				fy = y;
				memcpy(fw, want, 4);
			}
		}
	return report("flat", wrong, count, fx, fy, fw);
}

/* Frame 5: the depth bias. */
static int bias(GLuint smooth)
{
	static const float red[4] = { 1, 0, 0, 1 }, green[4] = { 0, 1, 0, 1 },
			   blue[4] = { 0, 0, 1, 1 }, yellow[4] = { 1, 1, 0, 1 };
	/* Window depth 0.5 + 64 r with r = 2^-24: clip z 2^-17. */
	const float behind = ldexpf(1.0f, -17);
	glClearColor(0, 0, 0, 1);
	glClearDepthf(1.0f);
	glClear(GL_COLOR_BUFFER_BIT | GL_DEPTH_BUFFER_BIT);
	glEnable(GL_DEPTH_TEST);
	glDepthFunc(GL_LESS);
	glDepthMask(GL_TRUE);
	struct vertex v[6];
	quad(v, -1, 1, 0, red);
	draw(smooth, v, 6);
	glEnable(GL_POLYGON_OFFSET_FILL);
	const struct {
		float x0, x1, units;
		const float *colour;
	} q[3] = {
		{ -1, -1.0f / 3, -48, green },
		{ -1.0f / 3, 1.0f / 3, -16, blue },
		{ 1.0f / 3, 1, -96, yellow },
	};
	for (int i = 0; i < 3; i++) {
		glPolygonOffset(0.0f, q[i].units);
		quad(v, q[i].x0, q[i].x1, behind, q[i].colour);
		draw(smooth, v, 6);
	}
	glDisable(GL_POLYGON_OFFSET_FILL);
	glDisable(GL_DEPTH_TEST);
	if (!read_back())
		return fail("glReadPixels"), -1;
	static const uint8_t want_of[3][4] = {
		{ 0, 255, 0, 255 }, { 255, 0, 0, 255 }, { 255, 255, 0, 255 },
	};
	int wrong = 0, count = 0, fx = 0, fy = 0;
	const uint8_t *fw = want_of[0];
	for (int y = 1; y < HEIGHT - 1; y += 2)
		for (int x = 1; x < WIDTH - 1; x += 2) {
			/* The third of the frame, away from the borders between them. */
			double cx = (x + 0.5) / WIDTH * 3.0;
			int third = (int)cx;
			if (fabs(cx - third) < 0.06 || fabs(cx - third - 1) < 0.06)
				continue;
			count++;
			if (!near(&pixels[(y * WIDTH + x) * 4], want_of[third], 1) && !wrong++) {
				fx = x;
				fy = y;
				fw = want_of[third];
			}
		}
	return report("depth bias", wrong, count, fx, fy, fw);
}

static long frames(EGLDisplay display, struct gbm_device *gbm)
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
	GLuint target, depth, framebuffer;
	glGenTextures(1, &target);
	glBindTexture(GL_TEXTURE_2D, target);
	target_texture(GL_TEXTURE_2D, image);
	glGenRenderbuffers(1, &depth);
	glBindRenderbuffer(GL_RENDERBUFFER, depth);
	glRenderbufferStorage(GL_RENDERBUFFER, GL_DEPTH_COMPONENT32F, WIDTH, HEIGHT);
	glGenFramebuffers(1, &framebuffer);
	glBindFramebuffer(GL_FRAMEBUFFER, framebuffer);
	glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, target, 0);
	glFramebufferRenderbuffer(GL_FRAMEBUFFER, GL_DEPTH_ATTACHMENT, GL_RENDERBUFFER, depth);
	if (glCheckFramebufferStatus(GL_FRAMEBUFFER) != GL_FRAMEBUFFER_COMPLETE) {
		fail("the framebuffer");
		goto out;
	}
	glViewport(0, 0, WIDTH, HEIGHT);
	GLuint smooth = program(vs_smooth, fs_smooth);
	GLuint flat_program = program(vs_flat, fs_flat);
	if (!smooth || !flat_program) {
		fail("the programs");
		goto out;
	}
	glGenBuffers(1, &vbo);
	long parts[4] = {
		loaded_depth(smooth),
		blend(smooth),
		flat(flat_program),
		bias(smooth),
	};
	wrong = 0;
	for (int i = 0; i < 4; i++) {
		if (parts[i] < 0) {
			wrong = -1;
			break;
		}
		wrong += parts[i];
	}
out:
	glBindFramebuffer(GL_FRAMEBUFFER, 0);
	glDeleteFramebuffers(1, &framebuffer);
	glDeleteRenderbuffers(1, &depth);
	glDeleteTextures(1, &target);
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
	const EGLint attributes[] = { EGL_CONTEXT_CLIENT_VERSION, 3, EGL_NONE };
	EGLContext context = eglCreateContext(display, EGL_NO_CONFIG_KHR, EGL_NO_CONTEXT, attributes);
	if (context == EGL_NO_CONTEXT)
		return fail("eglCreateContext");
	if (!eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, context))
		return fail("eglMakeCurrent");
	printf("gz9-blend: GL_RENDERER %s\n", (const char *)glGetString(GL_RENDERER));
	printf("gz9-blend: GL_VERSION %s\n", (const char *)glGetString(GL_VERSION));

	long wrong = frames(display, gbm);
	if (wrong == 0)
		printf("gz9-blend: blending, the depth tests, the stored depth, flat varyings and the depth bias match\n");

	eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
	eglDestroyContext(display, context);
	eglTerminate(display);
	gbm_device_destroy(gbm);
	close(node);
	printf("gz9-blend: done\n");
	return wrong == 0 ? 0 : 1;
}
