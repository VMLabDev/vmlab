/*
 * The GLES 3.0 program of asahi GZ18b (hv/docs/plans/phase-asahi/
 * GZ18-REPORT.md, S2): a transform feedback of triangles in the guest, its
 * buffer and its primitives-written query read back exact, and the picture
 * of the same draws checked.
 *
 * One transform feedback in GL_TRIANGLES mode, inside one
 * GL_TRANSFORM_FEEDBACK_PRIMITIVES_WRITTEN query, holds two draws: one
 * triangle (glDrawArrays of 3 vertices) and then two (glDrawArrays of 6
 * vertices from the 4th). The vertex shader captures, interleaved, its
 * gl_Position (the attribute moved by a uniform, all values exact in
 * binary) and a flat uint made from gl_VertexID. So the buffer must hold
 * the 9 vertices in order, 5 words each, and the words after them the
 * pattern it was filled with, and the query must read 3. The second draw
 * appends after the first, which needs the transform feedback offsets that
 * Mesa's kernels keep across draws.
 *
 * Card GZ18c adds two modes, named by the first argument:
 *
 *   separate  GL_SEPARATE_ATTRIBS: gl_Position into buffer 0 and v_id into
 *             buffer 1, so the second buffer of a separate capture is
 *             checked (F5 of GZ18b-REPORT.md);
 *   wide      interleaved, gl_Position, a vec4 v_wide and v_id, 9 words a
 *             vertex, so a capture of four components of a user varying
 *             is checked (F6).
 *
 * With no argument the program captures as GZ18b's did. In every mode
 * each buffer must hold its vertices in order and the pattern after them.
 *
 * The three triangles are drawn into an RGBA8 renderbuffer of 64 by 64,
 * red, green and blue on the clear colour. Every pixel is read back:
 * a pixel whose centre is inside a triangle by more than a pixel must have
 * its colour, one outside every triangle by more than a pixel the clear
 * colour, and pixels on an edge are not counted (GX5).
 *
 * Mesa's GL driver draws with transform feedback through a pass-through
 * geometry shader (GF28), a chain of compute launches in the render batch
 * (GF27) followed by an indirect indexed draw. The values are there only if
 * the GPU model ran the chain and the draw. Each of the frames is timed
 * from the first draw to the return of glFinish (GU12); the first includes
 * the compilation of the shaders. Written for this repo (C1, D3); it
 * copies nothing of Mesa.
 */
#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES3/gl3.h>
#include <math.h>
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
#define FRAMES 5
#define VERTICES 9
/* The vertices each buffer has room for: more than are drawn. */
#define ROOM 16
/* The most words of a vertex in one buffer, and the most buffers. */
#define MAX_STRIDE 9
#define MAX_BUFFERS 2
#define PATTERN 0xdeadbeefu

/* The captured varyings: their names and their words. */
enum varying { POSITION, WIDE, ID };
static const char *const varying_names[] = { "gl_Position", "v_wide", "v_id" };
static const unsigned varying_words[] = { 4, 4, 1 };

/* A mode: the varyings it captures, in order, and the buffer mode. */
struct mode {
	const char *name;
	GLenum buffer_mode;
	unsigned count;
	enum varying varyings[3];
};
static const struct mode modes[] = {
	{ "interleaved", GL_INTERLEAVED_ATTRIBS, 2, { POSITION, ID } },
	{ "separate", GL_SEPARATE_ATTRIBS, 2, { POSITION, ID } },
	{ "wide", GL_INTERLEAVED_ATTRIBS, 3, { POSITION, WIDE, ID } },
};

static int fail(const char *what)
{
	printf("gz18-xfb: %s failed (EGL error 0x%x, GL error 0x%x)\n", what,
	       eglGetError(), glGetError());
	return 1;
}

/* Clip-space x and y of the three triangles, counter-clockwise, before
 * the shift: one on the left, two on the right. Multiples of 1/16. */
static const GLfloat positions[VERTICES * 2] = {
	-0.875f, -0.75f, -0.125f, -0.75f, -0.5f, 0.75f,
	0.125f, -0.875f, 0.875f, -0.875f, 0.5f, -0.125f,
	0.125f, 0.125f, 0.875f, 0.125f, 0.5f, 0.875f,
};
static const GLfloat shift[2] = { 0.0625f, -0.0625f };
static const GLfloat colours[3][4] = {
	{ 1.0f, 0.0f, 0.0f, 1.0f },
	{ 0.0f, 1.0f, 0.0f, 1.0f },
	{ 0.0f, 0.0f, 1.0f, 1.0f },
};
static const GLfloat clear_colour[4] = { 0.25f, 0.5f, 0.75f, 1.0f };
static const uint8_t clear_expect[4] = { 64, 128, 191, 255 };

static const char *vs_source =
	"#version 300 es\n"
	"in vec2 pos;\n"
	"in vec4 colour;\n"
	"uniform vec2 shift;\n"
	"out vec4 v_colour;\n"
	"out vec4 v_wide;\n"
	"flat out uint v_id;\n"
	"void main() {\n"
	"    v_colour = colour;\n"
	"    float id = float(gl_VertexID);\n"
	"    v_wide = vec4(id + 0.5, id * -2.0, id + 16.0, pos.x);\n"
	"    v_id = uint(gl_VertexID) * 7u + 256u;\n"
	"    gl_Position = vec4(pos + shift, 0.5, 1.0);\n"
	"}\n";
static const char *fs_source =
	"#version 300 es\n"
	"precision mediump float;\n"
	"in vec4 v_colour;\n"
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
		printf("gz18-xfb: a shader does not compile: %s\n", log);
		return 0;
	}
	return s;
}

static double now_us(void)
{
	struct timespec t;
	clock_gettime(CLOCK_MONOTONIC, &t);
	return t.tv_sec * 1e6 + t.tv_nsec / 1e3;
}

/* Word w of varying `which` of vertex v, as the shader writes it. */
static uint32_t want_word(unsigned v, enum varying which, unsigned w)
{
	float f;
	if (which == ID)
		return v * 7u + 256u;
	if (which == WIDE) {
		const float wide[4] = { v + 0.5f, v * -2.0f, v + 16.0f, positions[v * 2] };
		f = wide[w];
	} else {
		switch (w) {
		case 0: f = positions[v * 2] + shift[0]; break;
		case 1: f = positions[v * 2 + 1] + shift[1]; break;
		case 2: f = 0.5f; break;
		default: f = 1.0f; break;
		}
	}
	uint32_t u;
	memcpy(&u, &f, 4);
	return u;
}

/* The edge function of the pixel centre (px, py) against the edge a to b
 * of a triangle, in pixels: positive inside a counter-clockwise one. */
static double edge(double ax, double ay, double bx, double by, double px, double py)
{
	double len = sqrt((bx - ax) * (bx - ax) + (by - ay) * (by - ay));
	return ((bx - ax) * (py - ay) - (by - ay) * (px - ax)) / len;
}

/* How far inside triangle t the centre of pixel (x, y) is, in pixels:
 * negative outside. Rows count from the bottom, as glReadPixels gives. */
static double inside(unsigned t, int x, int y)
{
	double vx[3], vy[3];
	for (int i = 0; i < 3; i++) {
		vx[i] = (positions[(t * 3 + i) * 2] + shift[0] + 1.0) * 0.5 * WIDTH;
		vy[i] = (positions[(t * 3 + i) * 2 + 1] + shift[1] + 1.0) * 0.5 * HEIGHT;
	}
	double px = x + 0.5, py = y + 0.5, d = 1e9;
	for (int i = 0; i < 3; i++) {
		double e = edge(vx[i], vy[i], vx[(i + 1) % 3], vy[(i + 1) % 3], px, py);
		if (e < d)
			d = e;
	}
	return d;
}

static int near(const uint8_t *got, const uint8_t *want)
{
	for (int c = 0; c < 4; c++) {
		int d = got[c] - want[c];
		if (d < -1 || d > 1)
			return 0;
	}
	return 1;
}

/* Checks the picture: the pixels counted and the wrong ones. */
static long check_picture(const uint8_t *pixels, long *counted)
{
	long wrong = 0;
	*counted = 0;
	for (int y = 0; y < HEIGHT; y++) {
		for (int x = 0; x < WIDTH; x++) {
			const uint8_t *p = pixels + (y * WIDTH + x) * 4;
			const uint8_t *want = NULL;
			uint8_t colour[4];
			int edge_pixel = 0;
			for (unsigned t = 0; t < 3; t++) {
				double d = inside(t, x, y);
				if (d > 1.0) {
					for (int c = 0; c < 4; c++)
						colour[c] = (uint8_t)(colours[t][c] * 255.0f + 0.5f);
					want = colour;
				} else if (d > -1.0) {
					edge_pixel = 1;
				}
			}
			if (!want && !edge_pixel)
				want = clear_expect;
			if (!want || edge_pixel)
				continue;
			(*counted)++;
			if (!near(p, want)) {
				if (wrong < 8)
					printf("gz18-xfb: pixel (%d, %d) is %u %u %u %u, not %u %u %u %u\n",
					       x, y, p[0], p[1], p[2], p[3], want[0], want[1], want[2], want[3]);
				wrong++;
			}
		}
	}
	return wrong;
}

int main(int argc, char **argv)
{
	const struct mode *mode = &modes[0];
	if (argc > 1) {
		mode = NULL;
		for (unsigned i = 0; i < sizeof(modes) / sizeof(modes[0]); i++)
			if (strcmp(argv[1], modes[i].name) == 0)
				mode = &modes[i];
		if (!mode) {
			printf("gz18-xfb: no mode %s\n", argv[1]);
			return 2;
		}
	}
	/* Each buffer's varyings and stride: one buffer, or one a varying. */
	unsigned buffers = mode->buffer_mode == GL_SEPARATE_ATTRIBS ? mode->count : 1;
	unsigned stride[MAX_BUFFERS] = { 0 };
	for (unsigned i = 0; i < mode->count; i++)
		stride[buffers == 1 ? 0 : i] += varying_words[mode->varyings[i]];
	unsigned words_total = 0;
	for (unsigned b = 0; b < buffers; b++)
		words_total += ROOM * stride[b];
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
		EGL_CONTEXT_MINOR_VERSION, 0,
		EGL_NONE,
	};
	EGLContext context = eglCreateContext(display, EGL_NO_CONFIG_KHR, EGL_NO_CONTEXT, attributes);
	if (context == EGL_NO_CONTEXT)
		return fail("eglCreateContext of GLES 3.0");
	if (!eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, context))
		return fail("eglMakeCurrent");
	printf("gz18-xfb: GL_RENDERER %s\n", (const char *)glGetString(GL_RENDERER));
	printf("gz18-xfb: GL_VERSION %s\n", (const char *)glGetString(GL_VERSION));
	printf("gz18-xfb: mode %s, %u buffers, %u words\n", mode->name, buffers, words_total);

	GLuint vs = shader(GL_VERTEX_SHADER, vs_source);
	GLuint fs = shader(GL_FRAGMENT_SHADER, fs_source);
	if (!vs || !fs)
		return fail("the shaders");
	GLuint program = glCreateProgram();
	glAttachShader(program, vs);
	glAttachShader(program, fs);
	const char *varyings[3];
	for (unsigned i = 0; i < mode->count; i++)
		varyings[i] = varying_names[mode->varyings[i]];
	glTransformFeedbackVaryings(program, mode->count, varyings, mode->buffer_mode);
	glBindAttribLocation(program, 0, "pos");
	glBindAttribLocation(program, 1, "colour");
	glLinkProgram(program);
	GLint ok = 0;
	glGetProgramiv(program, GL_LINK_STATUS, &ok);
	if (!ok)
		return fail("glLinkProgram");
	glUseProgram(program);
	glUniform2f(glGetUniformLocation(program, "shift"), shift[0], shift[1]);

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

	GLfloat attribs[VERTICES * 6];
	for (int v = 0; v < VERTICES; v++) {
		attribs[v * 6] = positions[v * 2];
		attribs[v * 6 + 1] = positions[v * 2 + 1];
		memcpy(&attribs[v * 6 + 2], colours[v / 3], sizeof(colours[0]));
	}
	GLuint vbo, xfb[MAX_BUFFERS];
	glGenBuffers(1, &vbo);
	glGenBuffers(buffers, xfb);
	glBindBuffer(GL_ARRAY_BUFFER, vbo);
	glBufferData(GL_ARRAY_BUFFER, sizeof(attribs), attribs, GL_STATIC_DRAW);
	glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 6 * sizeof(GLfloat), (void *)0);
	glVertexAttribPointer(1, 4, GL_FLOAT, GL_FALSE, 6 * sizeof(GLfloat),
			      (void *)(2 * sizeof(GLfloat)));
	glEnableVertexAttribArray(0);
	glEnableVertexAttribArray(1);
	GLuint query;
	glGenQueries(1, &query);

	static uint32_t words[ROOM * MAX_STRIDE];
	static uint8_t pixels[WIDTH * HEIGHT * 4];
	int status = 0;
	for (int frame = 1; frame <= FRAMES; frame++) {
		for (unsigned i = 0; i < ROOM * MAX_STRIDE; i++)
			words[i] = PATTERN;
		for (unsigned b = 0; b < buffers; b++) {
			glBindBuffer(GL_TRANSFORM_FEEDBACK_BUFFER, xfb[b]);
			glBufferData(GL_TRANSFORM_FEEDBACK_BUFFER, ROOM * stride[b] * 4, words,
				     GL_DYNAMIC_READ);
			glBindBufferBase(GL_TRANSFORM_FEEDBACK_BUFFER, b, xfb[b]);
		}
		glClearColor(clear_colour[0], clear_colour[1], clear_colour[2], clear_colour[3]);
		glClear(GL_COLOR_BUFFER_BIT);
		glFinish();

		double start = now_us();
		glBeginQuery(GL_TRANSFORM_FEEDBACK_PRIMITIVES_WRITTEN, query);
		glBeginTransformFeedback(GL_TRIANGLES);
		glDrawArrays(GL_TRIANGLES, 0, 3);
		glDrawArrays(GL_TRIANGLES, 3, 6);
		glEndTransformFeedback();
		glEndQuery(GL_TRANSFORM_FEEDBACK_PRIMITIVES_WRITTEN);
		glFinish();
		double took = now_us() - start;
		if (glGetError() != GL_NO_ERROR)
			return fail("the draws with transform feedback");

		GLuint written = 0;
		glGetQueryObjectuiv(query, GL_QUERY_RESULT, &written);
		long wrong = 0;
		for (unsigned b = 0; b < buffers; b++) {
			glBindBuffer(GL_TRANSFORM_FEEDBACK_BUFFER, xfb[b]);
			const uint32_t *got = glMapBufferRange(GL_TRANSFORM_FEEDBACK_BUFFER, 0,
							       ROOM * stride[b] * 4, GL_MAP_READ_BIT);
			if (!got)
				return fail("glMapBufferRange");
			for (unsigned i = 0; i < ROOM * stride[b]; i++) {
				unsigned v = i / stride[b], at = i % stride[b];
				uint32_t want = PATTERN;
				/* The varying of the buffer that word `at` is part of. */
				for (unsigned k = 0; v < VERTICES && k < mode->count; k++) {
					if (buffers > 1 && k != b)
						continue;
					unsigned n = varying_words[mode->varyings[k]];
					if (at < n) {
						want = want_word(v, mode->varyings[k], at);
						break;
					}
					at -= n;
				}
				if (got[i] != want) {
					if (wrong < 8 || frame == 1)
						printf("gz18-xfb: frame %d: buffer %u word %u is 0x%08x, not 0x%08x\n",
						       frame, b, i, got[i], want);
					wrong++;
				}
			}
			glUnmapBuffer(GL_TRANSFORM_FEEDBACK_BUFFER);
		}
		glReadPixels(0, 0, WIDTH, HEIGHT, GL_RGBA, GL_UNSIGNED_BYTE, pixels);
		long counted = 0;
		long bad = check_picture(pixels, &counted);
		printf("gz18-xfb: frame %d: %.0f us from the first draw to glFinish\n", frame, took);
		printf("gz18-xfb: frame %d: %u primitives written, %ld of %u words are wrong, "
		       "%ld of %ld pixels are wrong\n",
		       frame, written, wrong, words_total, bad, counted);
		if (written != 3 || wrong != 0 || bad != 0 || counted == 0)
			status = 1;
	}
	if (status == 0)
		printf("gz18-xfb: the buffer, the query and the picture are exact\n");

	glDeleteQueries(1, &query);
	glDeleteBuffers(1, &vbo);
	glDeleteBuffers(buffers, xfb);
	glDeleteFramebuffers(1, &fbo);
	glDeleteRenderbuffers(1, &rb);
	eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
	eglDestroyContext(display, context);
	eglTerminate(display);
	printf("gz18-xfb: done\n");
	return status;
}
