/*
 * The GLES 3.1 program of asahi GZ16d (hv/docs/plans/phase-asahi/GS1-GPU.md,
 * row GZ16, the seam; GZ16-REPORT.md and GZ16c-REPORT.md): a compute shader
 * writes an image, the next frame draws it as a texture, and the read-back
 * matches.
 *
 * Two cases, each of two rounds. A round is a compute dispatch, a
 * glMemoryBarrier with GL_TEXTURE_FETCH_BARRIER_BIT, and a frame that draws
 * the image with texelFetch into an RGBA8 renderbuffer of 64 by 64, read
 * back with glReadPixels and checked at every pixel. The second round
 * changes the image, so its frame shows the change only if the renderer
 * dropped the texture it had converted for the first frame (GD14).
 *
 * - store: a 64 by 64 RGBA8 image, every texel stored by imageStore with
 *   (4x, 4y, salt, 255 - salt) / 255, salt 0x11 and then 0x5a.
 * - atomic: a 32 by 32 R32UI image, which glTexSubImage2D sets to
 *   0x10000 + x + 32y. A grid of 64 by 64 threads adds gx + 64gy + 1 to the
 *   texel (gx / 2, gy / 2) by imageAtomicAdd, four threads a texel, so each
 *   texel grows by 8x + 512y + 134 in each round. GLES 3.1 has image
 *   atomics through OES_shader_image_atomic, which Mesa's driver exposes. The frame draws each
 *   texel over 2 by 2 pixels, its four bytes as the pixel's four channels.
 *
 * Mesa makes an image store an imgw and an image atomic a store by address
 * (GZ16b, GZ16c); the values are there only if the renderer translated the
 * kernel, wrote the image back in its layout, and the next draw read it.
 * Written for this repo (C1, D3); it copies nothing of Mesa.
 */
#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES3/gl31.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifndef EGL_PLATFORM_SURFACELESS_MESA
#define EGL_PLATFORM_SURFACELESS_MESA 0x31DD
#endif
#ifndef EGL_NO_CONFIG_KHR
#define EGL_NO_CONFIG_KHR ((EGLConfig)0)
#endif

#define SIZE 64
#define ATOMIC 32

static int fail(const char *what)
{
	printf("gz16-img: %s failed (EGL error 0x%x, GL error 0x%x)\n", what,
	       eglGetError(), glGetError());
	return 1;
}

static const char *store_source =
	"#version 310 es\n"
	"layout(local_size_x = 8, local_size_y = 8) in;\n"
	"layout(rgba8, binding = 0) writeonly uniform highp image2D img;\n"
	"uniform uint salt;\n"
	"void main() {\n"
	"    ivec2 p = ivec2(gl_GlobalInvocationID.xy);\n"
	"    vec4 c = vec4(float(p.x * 4), float(p.y * 4), float(salt), float(255u - salt));\n"
	"    imageStore(img, p, c / 255.0);\n"
	"}\n";

static const char *atomic_source =
	"#version 310 es\n"
	"#extension GL_OES_shader_image_atomic : require\n"
	"layout(local_size_x = 8, local_size_y = 8) in;\n"
	"layout(r32ui, binding = 0) coherent uniform highp uimage2D img;\n"
	"void main() {\n"
	"    uvec2 g = gl_GlobalInvocationID.xy;\n"
	"    imageAtomicAdd(img, ivec2(g / 2u), g.x + 64u * g.y + 1u);\n"
	"}\n";

static const char *vertex_source =
	"#version 310 es\n"
	"void main() {\n"
	"    vec2 p = vec2(float((gl_VertexID & 1) * 4 - 1), float((gl_VertexID & 2) * 2 - 1));\n"
	"    gl_Position = vec4(p, 0.0, 1.0);\n"
	"}\n";

static const char *draw_store_source =
	"#version 310 es\n"
	"precision highp float;\n"
	"uniform highp sampler2D tex;\n"
	"out vec4 color;\n"
	"void main() { color = texelFetch(tex, ivec2(gl_FragCoord.xy), 0); }\n";

static const char *draw_atomic_source =
	"#version 310 es\n"
	"precision highp float;\n"
	"uniform highp usampler2D tex;\n"
	"out vec4 color;\n"
	"void main() {\n"
	"    uint v = texelFetch(tex, ivec2(gl_FragCoord.xy) / 2, 0).x;\n"
	"    uvec4 b = (uvec4(v) >> uvec4(0u, 8u, 16u, 24u)) & 255u;\n"
	"    color = vec4(b) / 255.0;\n"
	"}\n";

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
		printf("gz16-img: a shader does not compile: %s\n", log);
		return 0;
	}
	return s;
}

static GLuint link(GLuint a, GLuint b)
{
	if (!a)
		return 0;
	GLuint p = glCreateProgram();
	glAttachShader(p, a);
	if (b)
		glAttachShader(p, b);
	glLinkProgram(p);
	GLint ok = 0;
	glGetProgramiv(p, GL_LINK_STATUS, &ok);
	if (!ok) {
		printf("gz16-img: a program does not link\n");
		return 0;
	}
	return p;
}

/* Draw the texture into the frame with `program` and read it back. */
static int frame(GLuint program, GLuint texture, uint8_t *pixels)
{
	glMemoryBarrier(GL_TEXTURE_FETCH_BARRIER_BIT);
	glViewport(0, 0, SIZE, SIZE);
	glClearColor(0, 0, 0, 0);
	glClear(GL_COLOR_BUFFER_BIT);
	glUseProgram(program);
	glActiveTexture(GL_TEXTURE0);
	glBindTexture(GL_TEXTURE_2D, texture);
	glUniform1i(glGetUniformLocation(program, "tex"), 0);
	glDrawArrays(GL_TRIANGLES, 0, 3);
	glReadPixels(0, 0, SIZE, SIZE, GL_RGBA, GL_UNSIGNED_BYTE, pixels);
	return glGetError() == GL_NO_ERROR ? 0 : fail("the frame");
}

/* Compare the frame with what it should be; returns the wrong pixels. */
static long compare(const char *name, int round, const uint8_t *got, const uint8_t *want)
{
	long wrong = 0;
	for (int i = 0; i < SIZE * SIZE; i++) {
		if (memcmp(got + 4 * i, want + 4 * i, 4) == 0)
			continue;
		if (wrong < 8)
			printf("gz16-img: %s %d: pixel (%d, %d) is %02x%02x%02x%02x, not %02x%02x%02x%02x\n",
			       name, round, i % SIZE, i / SIZE, got[4 * i], got[4 * i + 1],
			       got[4 * i + 2], got[4 * i + 3], want[4 * i], want[4 * i + 1],
			       want[4 * i + 2], want[4 * i + 3]);
		wrong++;
	}
	printf("gz16-img: %s %d: %ld of %d pixels are wrong\n", name, round, wrong, SIZE * SIZE);
	return wrong;
}

int main(void)
{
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
	const EGLint attributes[] = {
		EGL_CONTEXT_MAJOR_VERSION, 3,
		EGL_CONTEXT_MINOR_VERSION, 1,
		EGL_NONE,
	};
	EGLContext context = eglCreateContext(display, EGL_NO_CONFIG_KHR, EGL_NO_CONTEXT, attributes);
	if (context == EGL_NO_CONTEXT)
		return fail("eglCreateContext of GLES 3.1");
	if (!eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, context))
		return fail("eglMakeCurrent");
	printf("gz16-img: GL_RENDERER %s\n", (const char *)glGetString(GL_RENDERER));

	GLuint vertex = shader(GL_VERTEX_SHADER, vertex_source);
	GLuint store = link(shader(GL_COMPUTE_SHADER, store_source), 0);
	GLuint atomic = link(shader(GL_COMPUTE_SHADER, atomic_source), 0);
	GLuint draw_store = link(vertex, shader(GL_FRAGMENT_SHADER, draw_store_source));
	GLuint draw_atomic = link(vertex, shader(GL_FRAGMENT_SHADER, draw_atomic_source));
	if (!vertex || !store || !atomic || !draw_store || !draw_atomic)
		return fail("the programs");

	GLuint fbo, rb, textures[2], vao;
	glGenFramebuffers(1, &fbo);
	glGenRenderbuffers(1, &rb);
	glBindRenderbuffer(GL_RENDERBUFFER, rb);
	glRenderbufferStorage(GL_RENDERBUFFER, GL_RGBA8, SIZE, SIZE);
	glBindFramebuffer(GL_FRAMEBUFFER, fbo);
	glFramebufferRenderbuffer(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_RENDERBUFFER, rb);
	if (glCheckFramebufferStatus(GL_FRAMEBUFFER) != GL_FRAMEBUFFER_COMPLETE)
		return fail("the framebuffer");
	glGenVertexArrays(1, &vao);
	glBindVertexArray(vao);
	glGenTextures(2, textures);
	for (int t = 0; t < 2; t++) {
		glBindTexture(GL_TEXTURE_2D, textures[t]);
		glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
		glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
	}
	glBindTexture(GL_TEXTURE_2D, textures[0]);
	glTexStorage2D(GL_TEXTURE_2D, 1, GL_RGBA8, SIZE, SIZE);
	glBindTexture(GL_TEXTURE_2D, textures[1]);
	glTexStorage2D(GL_TEXTURE_2D, 1, GL_R32UI, ATOMIC, ATOMIC);
	static uint32_t init[ATOMIC * ATOMIC];
	for (int i = 0; i < ATOMIC * ATOMIC; i++)
		init[i] = 0x10000u + (uint32_t)i;
	glTexSubImage2D(GL_TEXTURE_2D, 0, 0, 0, ATOMIC, ATOMIC, GL_RED_INTEGER, GL_UNSIGNED_INT, init);
	if (glGetError() != GL_NO_ERROR)
		return fail("the textures");

	static uint8_t got[SIZE * SIZE * 4], want[SIZE * SIZE * 4];
	int status = 0;

	/* store */
	const GLuint salts[2] = { 0x11, 0x5a };
	for (int round = 0; round < 2; round++) {
		glUseProgram(store);
		glUniform1ui(glGetUniformLocation(store, "salt"), salts[round]);
		glBindImageTexture(0, textures[0], 0, GL_FALSE, 0, GL_WRITE_ONLY, GL_RGBA8);
		glDispatchCompute(SIZE / 8, SIZE / 8, 1);
		if (glGetError() != GL_NO_ERROR)
			return fail("the dispatch of store");
		if (frame(draw_store, textures[0], got))
			return 1;
		for (int i = 0; i < SIZE * SIZE; i++) {
			uint8_t *w = want + 4 * i;
			w[0] = (uint8_t)(i % SIZE * 4);
			w[1] = (uint8_t)(i / SIZE * 4);
			w[2] = (uint8_t)salts[round];
			w[3] = (uint8_t)(255 - salts[round]);
		}
		if (compare("store", round + 1, got, want) != 0)
			status = 1;
	}

	/* atomic */
	for (int round = 0; round < 2; round++) {
		glUseProgram(atomic);
		glBindImageTexture(0, textures[1], 0, GL_FALSE, 0, GL_READ_WRITE, GL_R32UI);
		glDispatchCompute(SIZE / 8, SIZE / 8, 1);
		if (glGetError() != GL_NO_ERROR)
			return fail("the dispatch of atomic");
		if (frame(draw_atomic, textures[1], got))
			return 1;
		for (int i = 0; i < SIZE * SIZE; i++) {
			uint32_t x = (uint32_t)(i % SIZE / 2), y = (uint32_t)(i / SIZE / 2);
			uint32_t v = 0x10000u + x + ATOMIC * y + (uint32_t)(round + 1) * (8 * x + 512 * y + 134);
			for (int c = 0; c < 4; c++)
				want[4 * i + c] = (uint8_t)(v >> (8 * c));
		}
		if (compare("atomic", round + 1, got, want) != 0)
			status = 1;
	}

	glDeleteTextures(2, textures);
	glDeleteRenderbuffers(1, &rb);
	glDeleteFramebuffers(1, &fbo);
	eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
	eglDestroyContext(display, context);
	eglTerminate(display);
	printf("gz16-img: done\n");
	return status;
}
