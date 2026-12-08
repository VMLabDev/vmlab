/*
 * The GLES 3.1 program of asahi GZ14c (hv/docs/plans/phase-asahi/GS1-GPU.md,
 * GZ14-REPORT.md S3): a compute shader in the guest that fills a storage
 * buffer, dispatched directly and indirectly, and read back.
 *
 * The shader writes, for each thread, a function of its place in the grid
 * into the storage buffer at that place, counting the grid from
 * gl_NumWorkGroups, with a uniform that each dispatch sets. Three cases:
 *
 * - direct: glDispatchCompute(4, 3, 2) of groups of 8 by 4;
 * - indirect: glDispatchComputeIndirect from a buffer the CPU wrote, 2 by 5
 *   by 1 groups;
 * - indirect from a kernel: a first compute shader writes the three group
 *   counts (3, 2, 1) into the indirect buffer, a glMemoryBarrier with
 *   GL_COMMAND_BARRIER_BIT, and glDispatchComputeIndirect from it. Mesa puts
 *   both launches in one compute job, so the counts are there only if the
 *   GPU model read the indirect words after the first dispatch finished
 *   (GD10).
 *
 * Before each case the buffer is filled with a pattern; afterwards every
 * word of the grid must be the shader's value and every word past it the
 * pattern. Mesa makes each a compute job of CDM launches; the values are
 * there only if the GPU model translated Mesa's kernel and dispatched it
 * (GZ14c). Written for this repo (C1, D3); it copies nothing of Mesa.
 */
#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES3/gl31.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#ifndef EGL_PLATFORM_SURFACELESS_MESA
#define EGL_PLATFORM_SURFACELESS_MESA 0x31DD
#endif
#ifndef EGL_NO_CONFIG_KHR
#define EGL_NO_CONFIG_KHR ((EGLConfig)0)
#endif

#define LOCAL_X 8
#define LOCAL_Y 4
/* The words of the storage buffer: more than the largest grid. */
#define WORDS 1024
#define PATTERN 0xdeadbeefu

static int fail(const char *what)
{
	printf("gz14-cs: %s failed (EGL error 0x%x, GL error 0x%x)\n", what,
	       eglGetError(), glGetError());
	return 1;
}

static const char *fill_source =
	"#version 310 es\n"
	"layout(local_size_x = 8, local_size_y = 4, local_size_z = 1) in;\n"
	"layout(std430, binding = 0) buffer Out { uint w[]; };\n"
	"uniform uint salt;\n"
	"void main() {\n"
	"    uvec3 g = gl_GlobalInvocationID;\n"
	"    uvec3 n = gl_NumWorkGroups * gl_WorkGroupSize;\n"
	"    uint i = (g.z * n.y + g.y) * n.x + g.x;\n"
	"    w[i] = i * 3u + salt + (gl_LocalInvocationIndex << 20);\n"
	"}\n";

static const char *counts_source =
	"#version 310 es\n"
	"layout(local_size_x = 1) in;\n"
	"layout(std430, binding = 1) buffer Counts { uint c[3]; };\n"
	"void main() { c[0] = 3u; c[1] = 2u; c[2] = 1u; }\n";

static GLuint program(const char *source)
{
	GLuint s = glCreateShader(GL_COMPUTE_SHADER);
	glShaderSource(s, 1, &source, NULL);
	glCompileShader(s);
	GLint ok = 0;
	glGetShaderiv(s, GL_COMPILE_STATUS, &ok);
	if (!ok) {
		char log[512];
		glGetShaderInfoLog(s, sizeof(log), NULL, log);
		printf("gz14-cs: the shader does not compile: %s\n", log);
		return 0;
	}
	GLuint p = glCreateProgram();
	glAttachShader(p, s);
	glLinkProgram(p);
	glGetProgramiv(p, GL_LINK_STATUS, &ok);
	if (!ok) {
		printf("gz14-cs: the program does not link\n");
		return 0;
	}
	return p;
}

/* Fill the storage buffer with the pattern. */
static void fill(GLuint buffer)
{
	static uint32_t words[WORDS];
	for (int i = 0; i < WORDS; i++)
		words[i] = PATTERN;
	glBindBuffer(GL_SHADER_STORAGE_BUFFER, buffer);
	glBufferData(GL_SHADER_STORAGE_BUFFER, sizeof(words), words, GL_DYNAMIC_READ);
	glBindBufferBase(GL_SHADER_STORAGE_BUFFER, 0, buffer);
}

/* Read the storage buffer back and check it against a grid of `groups`
 * with `salt`. Returns the words that are wrong, or -1. */
static long check(const char *name, GLuint buffer, const GLuint groups[3], GLuint salt)
{
	glMemoryBarrier(GL_BUFFER_UPDATE_BARRIER_BIT);
	glBindBuffer(GL_SHADER_STORAGE_BUFFER, buffer);
	const uint32_t *w = glMapBufferRange(GL_SHADER_STORAGE_BUFFER, 0, WORDS * 4, GL_MAP_READ_BIT);
	if (!w)
		return fail("glMapBufferRange"), -1;
	unsigned nx = groups[0] * LOCAL_X, ny = groups[1] * LOCAL_Y, nz = groups[2];
	unsigned threads = nx * ny * nz;
	long wrong = 0;
	for (unsigned i = 0; i < WORDS; i++) {
		uint32_t want = PATTERN;
		if (i < threads) {
			unsigned x = i % nx, y = (i / nx) % ny;
			unsigned local = (y % LOCAL_Y) * LOCAL_X + x % LOCAL_X;
			want = i * 3u + salt + (local << 20);
		}
		if (w[i] != want) {
			if (wrong < 8)
				printf("gz14-cs: %s: word %u is 0x%08x, not 0x%08x\n", name, i, w[i], want);
			wrong++;
		}
	}
	glUnmapBuffer(GL_SHADER_STORAGE_BUFFER);
	printf("gz14-cs: %s: %ld of %u words are wrong, %u threads\n", name, wrong, WORDS, threads);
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
	printf("gz14-cs: GL_RENDERER %s\n", (const char *)glGetString(GL_RENDERER));
	printf("gz14-cs: GL_VERSION %s\n", (const char *)glGetString(GL_VERSION));

	GLuint fill_program = program(fill_source);
	GLuint counts_program = program(counts_source);
	if (!fill_program || !counts_program)
		return fail("the programs");
	GLint salt = glGetUniformLocation(fill_program, "salt");
	GLuint buffers[2];
	glGenBuffers(2, buffers);
	GLuint out = buffers[0], indirect = buffers[1];
	int status = 0;

	/* Direct. */
	const GLuint direct[3] = { 4, 3, 2 };
	fill(out);
	glUseProgram(fill_program);
	glUniform1ui(salt, 0x11);
	glDispatchCompute(direct[0], direct[1], direct[2]);
	if (glGetError() != GL_NO_ERROR)
		return fail("glDispatchCompute");
	if (check("direct", out, direct, 0x11) != 0)
		status = 1;
	else
		printf("gz14-cs: direct: the buffer is filled\n");

	/* Indirect, from counts the CPU wrote. */
	const GLuint counts[3] = { 2, 5, 1 };
	fill(out);
	glBindBuffer(GL_DISPATCH_INDIRECT_BUFFER, indirect);
	glBufferData(GL_DISPATCH_INDIRECT_BUFFER, sizeof(counts), counts, GL_STATIC_DRAW);
	glUseProgram(fill_program);
	glUniform1ui(salt, 0x22);
	glDispatchComputeIndirect(0);
	if (glGetError() != GL_NO_ERROR)
		return fail("glDispatchComputeIndirect");
	if (check("indirect", out, counts, 0x22) != 0)
		status = 1;
	else
		printf("gz14-cs: indirect: the buffer is filled\n");

	/* Indirect, from counts a kernel wrote in the same compute job. */
	const GLuint zero[3] = { 0, 0, 0 };
	const GLuint written[3] = { 3, 2, 1 };
	fill(out);
	glBindBuffer(GL_DISPATCH_INDIRECT_BUFFER, indirect);
	glBufferData(GL_DISPATCH_INDIRECT_BUFFER, sizeof(zero), zero, GL_DYNAMIC_COPY);
	glBindBufferBase(GL_SHADER_STORAGE_BUFFER, 1, indirect);
	glUseProgram(counts_program);
	glDispatchCompute(1, 1, 1);
	glMemoryBarrier(GL_COMMAND_BARRIER_BIT);
	glUseProgram(fill_program);
	glUniform1ui(salt, 0x33);
	glDispatchComputeIndirect(0);
	if (glGetError() != GL_NO_ERROR)
		return fail("glDispatchComputeIndirect after a kernel");
	if (check("indirect-from-kernel", out, written, 0x33) != 0)
		status = 1;
	else
		printf("gz14-cs: indirect-from-kernel: the buffer is filled\n");

	glDeleteBuffers(2, buffers);
	eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
	eglDestroyContext(display, context);
	eglTerminate(display);
	printf("gz14-cs: done\n");
	return status;
}
