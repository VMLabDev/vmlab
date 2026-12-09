/*
 * The GLES 3.2 program of asahi GZ19 (hv/docs/plans/phase-asahi/GS1-GPU.md,
 * row GZ19, GP-h step 3): a geometry shader and a tessellated patch in the
 * guest, each picture read back and compared with the picture of the same
 * program on the host's software GL.
 *
 * Two scenes of 64 by 64 into an RGBA8 renderbuffer:
 *
 *   gs    six points (GL_POINTS), each of its own flat colour. The
 *         geometry shader turns each into a quad of two triangles (a strip
 *         of four vertices) whose half size is 0.125 for an even
 *         gl_PrimitiveIDIn and 0.1875 for an odd one, and whose top two
 *         corners are darker than the bottom two. So the picture has the
 *         quads only if the geometry shader ran, with its primitive number.
 *
 *   tess  one patch of four control points (GL_PATCHES) in the quads
 *         domain. The control shader sets fixed levels (outer 2, 4, 2, 4,
 *         inner 4, 2, equal spacing) and passes the corners through, and
 *         the evaluation shader bends the unit square into a half ring
 *         around the centre: u is the angle over half a turn and v the
 *         radius from 12 to 28 pixels. The outer arc is four chords, which
 *         is the tessellation level: a circle would differ from it by up to
 *         two pixels. The colour depends on v only, so it is the same
 *         under either diagonal of each cell of the grid.
 *
 * Without an argument (the guest) it renders each scene FRAMES times, each
 * timed from the draw to the return of glFinish (GU12), checks that every
 * frame of a scene reads back the same as its first, and prints the last
 * picture as rows of hex RGB, top row first (`gz19-gst: <scene> row <y>
 * <hex>`), for the seam test to compare with the reference. With
 * `--reference <dir>` it writes <dir>/gs.ppm and <dir>/tess.ppm instead,
 * which hv/scripts/asahi-gz19-reference.sh runs on the host's llvmpipe.
 *
 * Mesa's GL driver for the AGX runs a geometry shader as a chain of compute
 * launches in the render batch and an indirect indexed draw from its heap
 * (GF27), and tessellation as its own chain ending in an indirect draw of
 * the evaluation shader (GF29). The picture is there only if the GPU model
 * ran both. Written for this repo (C1, D3); it copies nothing of Mesa.
 */
#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES3/gl32.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <time.h>

#ifndef EGL_PLATFORM_SURFACELESS_MESA
#define EGL_PLATFORM_SURFACELESS_MESA 0x31DD
#endif
#ifndef EGL_NO_CONFIG_KHR
#define EGL_NO_CONFIG_KHR ((EGLConfig)0)
#endif

#define WIDTH 64
#define HEIGHT 64
#define FRAMES 3
#define POINTS 6

static int fail(const char *what)
{
	printf("gz19-gst: %s failed (EGL error 0x%x, GL error 0x%x)\n", what,
	       eglGetError(), glGetError());
	return 1;
}

/* The points of the gs scene: clip-space x and y, multiples of 1/16. */
static const GLfloat points[POINTS * 2] = {
	-0.625f, 0.5f, 0.0f, 0.5f, 0.625f, 0.5f,
	-0.625f, -0.5f, 0.0f, -0.5f, 0.625f, -0.5f,
};
static const GLfloat point_colours[POINTS * 3] = {
	1.0f, 0.0f, 0.0f, 0.0f, 1.0f, 0.0f, 0.0f, 0.0f, 1.0f,
	1.0f, 1.0f, 0.0f, 0.0f, 1.0f, 1.0f, 1.0f, 0.0f, 1.0f,
};
/* The corners of the tess scene's patch: the unit square. */
static const GLfloat corners[4 * 2] = {
	0.0f, 0.0f, 1.0f, 0.0f, 1.0f, 1.0f, 0.0f, 1.0f,
};
static const GLfloat clear_colour[4] = { 0.25f, 0.25f, 0.25f, 1.0f };

static const char *gs_vs =
	"#version 320 es\n"
	"in vec2 pos;\n"
	"in vec3 colour;\n"
	"out vec3 g_colour;\n"
	"void main() {\n"
	"    g_colour = colour;\n"
	"    gl_Position = vec4(pos, 0.5, 1.0);\n"
	"}\n";
static const char *gs_gs =
	"#version 320 es\n"
	"layout(points) in;\n"
	"layout(triangle_strip, max_vertices = 4) out;\n"
	"in vec3 g_colour[];\n"
	"out vec3 f_colour;\n"
	"void main() {\n"
	"    float h = (gl_PrimitiveIDIn % 2 == 0) ? 0.125 : 0.1875;\n"
	"    vec4 c = gl_in[0].gl_Position;\n"
	"    f_colour = g_colour[0];\n"
	"    gl_Position = c + vec4(-h, -h, 0.0, 0.0); EmitVertex();\n"
	"    gl_Position = c + vec4(h, -h, 0.0, 0.0); EmitVertex();\n"
	"    f_colour = g_colour[0] * 0.5;\n"
	"    gl_Position = c + vec4(-h, h, 0.0, 0.0); EmitVertex();\n"
	"    gl_Position = c + vec4(h, h, 0.0, 0.0); EmitVertex();\n"
	"    EndPrimitive();\n"
	"}\n";
static const char *gs_fs =
	"#version 320 es\n"
	"precision highp float;\n"
	"in vec3 f_colour;\n"
	"out vec4 o;\n"
	"void main() { o = vec4(f_colour, 1.0); }\n";

static const char *tess_vs =
	"#version 320 es\n"
	"in vec2 pos;\n"
	"void main() { gl_Position = vec4(pos, 0.0, 1.0); }\n";
static const char *tess_tcs =
	"#version 320 es\n"
	"layout(vertices = 4) out;\n"
	"void main() {\n"
	"    gl_out[gl_InvocationID].gl_Position = gl_in[gl_InvocationID].gl_Position;\n"
	"    if (gl_InvocationID == 0) {\n"
	"        gl_TessLevelOuter[0] = 2.0;\n"
	"        gl_TessLevelOuter[1] = 4.0;\n"
	"        gl_TessLevelOuter[2] = 2.0;\n"
	"        gl_TessLevelOuter[3] = 4.0;\n"
	"        gl_TessLevelInner[0] = 4.0;\n"
	"        gl_TessLevelInner[1] = 2.0;\n"
	"    }\n"
	"}\n";
static const char *tess_tes =
	"#version 320 es\n"
	"layout(quads, equal_spacing, ccw) in;\n"
	"out float f_v;\n"
	"void main() {\n"
	"    vec4 a = mix(gl_in[0].gl_Position, gl_in[1].gl_Position, gl_TessCoord.x);\n"
	"    vec4 b = mix(gl_in[3].gl_Position, gl_in[2].gl_Position, gl_TessCoord.x);\n"
	"    vec4 p = mix(a, b, gl_TessCoord.y);\n"
	"    float angle = p.x * 3.14159265;\n"
	"    float radius = (12.0 + 16.0 * p.y) / 32.0;\n"
	"    f_v = p.y;\n"
	"    gl_Position = vec4(radius * cos(angle), radius * sin(angle) - 0.375, 0.5, 1.0);\n"
	"}\n";
static const char *tess_fs =
	"#version 320 es\n"
	"precision highp float;\n"
	"in float f_v;\n"
	"out vec4 o;\n"
	"void main() { o = vec4(0.25 + 0.5 * f_v, 0.875 - 0.5 * f_v, 0.5, 1.0); }\n";

static GLuint shader(GLenum kind, const char *source)
{
	GLuint s = glCreateShader(kind);
	glShaderSource(s, 1, &source, NULL);
	glCompileShader(s);
	GLint ok = 0;
	glGetShaderiv(s, GL_COMPILE_STATUS, &ok);
	if (!ok) {
		char log[1024];
		glGetShaderInfoLog(s, sizeof(log), NULL, log);
		printf("gz19-gst: a shader does not compile: %s\n", log);
		return 0;
	}
	return s;
}

/* A program of the shaders in `sources`, one for each kind in `kinds`, the
 * attribute `pos` at 0 and `colour` at 1. */
static GLuint program(const GLenum *kinds, const char *const *sources, int count)
{
	GLuint p = glCreateProgram();
	for (int i = 0; i < count; i++) {
		GLuint s = shader(kinds[i], sources[i]);
		if (!s)
			return 0;
		glAttachShader(p, s);
	}
	glBindAttribLocation(p, 0, "pos");
	glBindAttribLocation(p, 1, "colour");
	glLinkProgram(p);
	GLint ok = 0;
	glGetProgramiv(p, GL_LINK_STATUS, &ok);
	if (!ok) {
		char log[1024];
		glGetProgramInfoLog(p, sizeof(log), NULL, log);
		printf("gz19-gst: a program does not link: %s\n", log);
		return 0;
	}
	return p;
}

static double now_us(void)
{
	struct timespec t;
	clock_gettime(CLOCK_MONOTONIC, &t);
	return t.tv_sec * 1e6 + t.tv_nsec / 1e3;
}

struct scene {
	const char *name;
	GLuint program;
	GLuint vao;
};

/* Draws scene `s` and waits for it. */
static void draw(const struct scene *s)
{
	glClearColor(clear_colour[0], clear_colour[1], clear_colour[2], clear_colour[3]);
	glClear(GL_COLOR_BUFFER_BIT);
	glUseProgram(s->program);
	glBindVertexArray(s->vao);
	if (strcmp(s->name, "gs") == 0) {
		glDrawArrays(GL_POINTS, 0, POINTS);
	} else {
		glPatchParameteri(GL_PATCH_VERTICES, 4);
		glDrawArrays(GL_PATCHES, 0, 4);
	}
	glFinish();
}

/* Writes the picture, rows from the bottom as glReadPixels gives them, as
 * a binary PPM, top row first. */
static int write_ppm(const char *path, const uint8_t *pixels)
{
	FILE *f = fopen(path, "wb");
	if (!f)
		return 1;
	fprintf(f, "P6\n%d %d\n255\n", WIDTH, HEIGHT);
	for (int y = HEIGHT - 1; y >= 0; y--)
		for (int x = 0; x < WIDTH; x++)
			fwrite(pixels + (y * WIDTH + x) * 4, 1, 3, f);
	return fclose(f) != 0;
}

/* Prints the picture as rows of hex RGB, top row first. */
static void print_rows(const char *name, const uint8_t *pixels)
{
	static char hex[WIDTH * 6 + 1];
	for (int row = 0; row < HEIGHT; row++) {
		const uint8_t *line = pixels + (HEIGHT - 1 - row) * WIDTH * 4;
		for (int x = 0; x < WIDTH; x++)
			snprintf(hex + x * 6, 7, "%02x%02x%02x", line[x * 4], line[x * 4 + 1],
				 line[x * 4 + 2]);
		printf("gz19-gst: %s row %d %s\n", name, row, hex);
	}
}

/* The pixels of the picture that are not the clear colour. */
static long drawn(const uint8_t *pixels)
{
	long count = 0;
	for (int i = 0; i < WIDTH * HEIGHT; i++) {
		const uint8_t *p = pixels + i * 4;
		if (p[0] != 64 || p[1] != 64 || p[2] != 64)
			count++;
	}
	return count;
}

int main(int argc, char **argv)
{
	const char *reference = NULL;
	if (argc == 3 && strcmp(argv[1], "--reference") == 0)
		reference = argv[2];
	else if (argc != 1) {
		printf("usage: gz19-gst [--reference <dir>]\n");
		return 2;
	}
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
		EGL_CONTEXT_MINOR_VERSION, 2,
		EGL_NONE,
	};
	EGLContext context = eglCreateContext(display, EGL_NO_CONFIG_KHR, EGL_NO_CONTEXT, attributes);
	if (context == EGL_NO_CONTEXT)
		return fail("eglCreateContext of GLES 3.2");
	if (!eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, context))
		return fail("eglMakeCurrent");
	printf("gz19-gst: GL_RENDERER %s\n", (const char *)glGetString(GL_RENDERER));
	printf("gz19-gst: GL_VERSION %s\n", (const char *)glGetString(GL_VERSION));

	GLuint rb, fbo;
	glGenRenderbuffers(1, &rb);
	glBindRenderbuffer(GL_RENDERBUFFER, rb);
	glRenderbufferStorage(GL_RENDERBUFFER, GL_RGBA8, WIDTH, HEIGHT);
	glGenFramebuffers(1, &fbo);
	glBindFramebuffer(GL_FRAMEBUFFER, fbo);
	glFramebufferRenderbuffer(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_RENDERBUFFER, rb);
	if (glCheckFramebufferStatus(GL_FRAMEBUFFER) != GL_FRAMEBUFFER_COMPLETE)
		return fail("the framebuffer");
	glViewport(0, 0, WIDTH, HEIGHT);

	const GLenum gs_kinds[] = { GL_VERTEX_SHADER, GL_GEOMETRY_SHADER, GL_FRAGMENT_SHADER };
	const char *gs_sources[] = { gs_vs, gs_gs, gs_fs };
	const GLenum tess_kinds[] = { GL_VERTEX_SHADER, GL_TESS_CONTROL_SHADER,
				      GL_TESS_EVALUATION_SHADER, GL_FRAGMENT_SHADER };
	const char *tess_sources[] = { tess_vs, tess_tcs, tess_tes, tess_fs };
	struct scene scenes[2] = {
		{ "gs", program(gs_kinds, gs_sources, 3), 0 },
		{ "tess", program(tess_kinds, tess_sources, 4), 0 },
	};
	if (!scenes[0].program || !scenes[1].program)
		return fail("the programs");

	GLuint vaos[2], buffers[3];
	glGenVertexArrays(2, vaos);
	glGenBuffers(3, buffers);
	glBindVertexArray(vaos[0]);
	glBindBuffer(GL_ARRAY_BUFFER, buffers[0]);
	glBufferData(GL_ARRAY_BUFFER, sizeof(points), points, GL_STATIC_DRAW);
	glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, (void *)0);
	glEnableVertexAttribArray(0);
	glBindBuffer(GL_ARRAY_BUFFER, buffers[1]);
	glBufferData(GL_ARRAY_BUFFER, sizeof(point_colours), point_colours, GL_STATIC_DRAW);
	glVertexAttribPointer(1, 3, GL_FLOAT, GL_FALSE, 0, (void *)0);
	glEnableVertexAttribArray(1);
	glBindVertexArray(vaos[1]);
	glBindBuffer(GL_ARRAY_BUFFER, buffers[2]);
	glBufferData(GL_ARRAY_BUFFER, sizeof(corners), corners, GL_STATIC_DRAW);
	glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, (void *)0);
	glEnableVertexAttribArray(0);
	scenes[0].vao = vaos[0];
	scenes[1].vao = vaos[1];

	static uint8_t first[WIDTH * HEIGHT * 4], pixels[WIDTH * HEIGHT * 4];
	int status = 0;
	for (int i = 0; i < 2; i++) {
		const struct scene *s = &scenes[i];
		if (reference) {
			draw(s);
			glReadPixels(0, 0, WIDTH, HEIGHT, GL_RGBA, GL_UNSIGNED_BYTE, pixels);
			if (glGetError() != GL_NO_ERROR)
				return fail("the draw");
			char path[4096];
			snprintf(path, sizeof(path), "%s/%s.ppm", reference, s->name);
			if (write_ppm(path, pixels))
				return fail("the reference file");
			printf("gz19-gst: %s: the reference is %s, %ld pixels drawn\n", s->name, path,
			       drawn(pixels));
			continue;
		}
		for (int frame = 1; frame <= FRAMES; frame++) {
			double start = now_us();
			draw(s);
			double took = now_us() - start;
			glReadPixels(0, 0, WIDTH, HEIGHT, GL_RGBA, GL_UNSIGNED_BYTE, pixels);
			if (glGetError() != GL_NO_ERROR)
				return fail("the draw");
			long changed = 0;
			if (frame == 1)
				memcpy(first, pixels, sizeof(first));
			else
				for (int p = 0; p < WIDTH * HEIGHT * 4; p += 4)
					changed += memcmp(first + p, pixels + p, 4) != 0;
			printf("gz19-gst: %s frame %d: %.0f us from the draw to glFinish, "
			       "%ld pixels drawn, %ld differ from frame 1\n",
			       s->name, frame, took, drawn(pixels), changed);
			if (changed || drawn(pixels) == 0)
				status = 1;
		}
		print_rows(s->name, pixels);
	}
	if (status == 0 && !reference)
		printf("gz19-gst: every frame of each scene is the same and drawn\n");

	glDeleteBuffers(3, buffers);
	glDeleteVertexArrays(2, vaos);
	glDeleteFramebuffers(1, &fbo);
	glDeleteRenderbuffers(1, &rb);
	eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
	eglDestroyContext(display, context);
	eglTerminate(display);
	printf("gz19-gst: done\n");
	return status;
}
