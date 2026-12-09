/*
 * The GLES 3.0 program of asahi GZ25b (hv/docs/plans/phase-asahi/
 * GZ25-REPORT.md, S2): occlusion queries in the guest on Mesa's GL driver
 * for the AGX, each result read back, and the picture of the same draws
 * checked.
 *
 * GLES 3.0 has the boolean targets only (GL_ANY_SAMPLES_PASSED and
 * GL_ANY_SAMPLES_PASSED_CONSERVATIVE; GL_SAMPLES_PASSED is desktop GL's),
 * so each query reads true or false. In an RGBA8 renderbuffer of 100 by
 * 70, five queries in each of two frames:
 *
 *   0. GL_ANY_SAMPLES_PASSED around a quad over the left half: true.
 *   1. GL_ANY_SAMPLES_PASSED_CONSERVATIVE around the same quad: true.
 *   2. GL_ANY_SAMPLES_PASSED around a quad wholly right of the frame:
 *      false.
 *   3. GL_ANY_SAMPLES_PASSED around the outside quad in the first
 *      framebuffer, then the left half in a second framebuffer: true. The
 *      query spans two batches, two fragment jobs that name one slot, and
 *      reads true only if the second job's samples reach the slot that the
 *      first left at zero (GU17).
 *   4. The same with the outside quad in both framebuffers: false.
 *
 * The second frame reuses the query objects, so a query that kept its
 * first frame's value reads wrong there. Every pixel of both framebuffers
 * is read back: the left half the quad's colour, the right half the clear
 * colour. The quads' edges are on pixel edges, so no pixel is left out.
 * Written for this repo (C1, D3); it copies nothing of Mesa.
 */
#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES3/gl3.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#ifndef EGL_PLATFORM_SURFACELESS_MESA
#define EGL_PLATFORM_SURFACELESS_MESA 0x31DD
#endif
#ifndef EGL_NO_CONFIG_KHR
#define EGL_NO_CONFIG_KHR ((EGLConfig)0)
#endif

#define WIDTH 100
#define HEIGHT 70
#define FRAMES 2
#define QUERIES 5

static int fail(const char *what)
{
	printf("gz25-oq: %s failed (EGL error 0x%x, GL error 0x%x)\n", what, eglGetError(),
	       glGetError());
	return 1;
}

/* Two triangle strips: the left half, and a quad right of the frame. */
static const GLfloat positions[] = {
	-1.0f, -1.0f, 0.0f, -1.0f, -1.0f, 1.0f, 0.0f, 1.0f,
	1.5f,  -1.0f, 2.5f, -1.0f, 1.5f,  1.0f, 2.5f, 1.0f,
};
static const GLfloat quad_colour[4] = { 1.0f, 0.0f, 0.5f, 1.0f };
static const uint8_t quad_expect[4] = { 255, 0, 128, 255 };
static const GLfloat clear_colour[4] = { 0.25f, 0.5f, 0.75f, 1.0f };
static const uint8_t clear_expect[4] = { 64, 128, 191, 255 };

static const char *vs_source = "#version 300 es\n"
			       "in vec2 pos;\n"
			       "void main() { gl_Position = vec4(pos, 0.5, 1.0); }\n";
static const char *fs_source = "#version 300 es\n"
			       "precision mediump float;\n"
			       "uniform vec4 colour;\n"
			       "out vec4 o;\n"
			       "void main() { o = colour; }\n";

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
		printf("gz25-oq: a shader does not compile: %s\n", log);
		return 0;
	}
	return s;
}

static void left(void)
{
	glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
}

static void outside(void)
{
	glDrawArrays(GL_TRIANGLE_STRIP, 4, 4);
}

/* The wrong pixels of the framebuffer bound for reading. */
static long check_picture(uint8_t *pixels)
{
	glReadPixels(0, 0, WIDTH, HEIGHT, GL_RGBA, GL_UNSIGNED_BYTE, pixels);
	long wrong = 0;
	for (int y = 0; y < HEIGHT; y++)
		for (int x = 0; x < WIDTH; x++) {
			const uint8_t *p = pixels + (y * WIDTH + x) * 4;
			const uint8_t *want = x < WIDTH / 2 ? quad_expect : clear_expect;
			int same = 1;
			for (int c = 0; c < 4; c++) {
				int d = p[c] - want[c];
				same &= d >= -1 && d <= 1;
			}
			if (!same && wrong++ < 8)
				printf("gz25-oq: pixel (%d, %d) is %u %u %u %u, not %u %u %u %u\n", x,
				       y, p[0], p[1], p[2], p[3], want[0], want[1], want[2], want[3]);
		}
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
		EGL_CONTEXT_MAJOR_VERSION, 3, EGL_CONTEXT_MINOR_VERSION, 0, EGL_NONE,
	};
	EGLContext context = eglCreateContext(display, EGL_NO_CONFIG_KHR, EGL_NO_CONTEXT, attributes);
	if (context == EGL_NO_CONTEXT)
		return fail("eglCreateContext of GLES 3.0");
	if (!eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, context))
		return fail("eglMakeCurrent");
	printf("gz25-oq: GL_RENDERER %s\n", (const char *)glGetString(GL_RENDERER));
	printf("gz25-oq: GL_VERSION %s\n", (const char *)glGetString(GL_VERSION));

	GLuint vs = shader(GL_VERTEX_SHADER, vs_source);
	GLuint fs = shader(GL_FRAGMENT_SHADER, fs_source);
	if (!vs || !fs)
		return fail("the shaders");
	GLuint program = glCreateProgram();
	glAttachShader(program, vs);
	glAttachShader(program, fs);
	glBindAttribLocation(program, 0, "pos");
	glLinkProgram(program);
	GLint ok = 0;
	glGetProgramiv(program, GL_LINK_STATUS, &ok);
	if (!ok)
		return fail("glLinkProgram");
	glUseProgram(program);
	glUniform4fv(glGetUniformLocation(program, "colour"), 1, quad_colour);

	GLuint rb[2], fbo[2];
	glGenRenderbuffers(2, rb);
	glGenFramebuffers(2, fbo);
	for (int i = 0; i < 2; i++) {
		glBindRenderbuffer(GL_RENDERBUFFER, rb[i]);
		glRenderbufferStorage(GL_RENDERBUFFER, GL_RGBA8, WIDTH, HEIGHT);
		glBindFramebuffer(GL_FRAMEBUFFER, fbo[i]);
		glFramebufferRenderbuffer(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_RENDERBUFFER,
					  rb[i]);
		if (glCheckFramebufferStatus(GL_FRAMEBUFFER) != GL_FRAMEBUFFER_COMPLETE)
			return fail("a framebuffer");
	}
	glViewport(0, 0, WIDTH, HEIGHT);
	GLuint vbo;
	glGenBuffers(1, &vbo);
	glBindBuffer(GL_ARRAY_BUFFER, vbo);
	glBufferData(GL_ARRAY_BUFFER, sizeof(positions), positions, GL_STATIC_DRAW);
	glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 2 * sizeof(GLfloat), (void *)0);
	glEnableVertexAttribArray(0);
	GLuint queries[QUERIES];
	glGenQueries(QUERIES, queries);
	static const GLuint want[QUERIES] = { GL_TRUE, GL_TRUE, GL_FALSE, GL_TRUE, GL_FALSE };

	static uint8_t pixels[WIDTH * HEIGHT * 4];
	int status = 0;
	for (int frame = 1; frame <= FRAMES; frame++) {
		glClearColor(clear_colour[0], clear_colour[1], clear_colour[2], clear_colour[3]);
		for (int i = 0; i < 2; i++) {
			glBindFramebuffer(GL_FRAMEBUFFER, fbo[i]);
			glClear(GL_COLOR_BUFFER_BIT);
		}
		glFinish();
		glBindFramebuffer(GL_FRAMEBUFFER, fbo[0]);
		glBeginQuery(GL_ANY_SAMPLES_PASSED, queries[0]);
		left();
		glEndQuery(GL_ANY_SAMPLES_PASSED);
		glBeginQuery(GL_ANY_SAMPLES_PASSED_CONSERVATIVE, queries[1]);
		left();
		glEndQuery(GL_ANY_SAMPLES_PASSED_CONSERVATIVE);
		glBeginQuery(GL_ANY_SAMPLES_PASSED, queries[2]);
		outside();
		glEndQuery(GL_ANY_SAMPLES_PASSED);
		/* Across two batches: the first framebuffer, then the second. */
		glBeginQuery(GL_ANY_SAMPLES_PASSED, queries[3]);
		outside();
		glFlush();
		glBindFramebuffer(GL_FRAMEBUFFER, fbo[1]);
		left();
		glEndQuery(GL_ANY_SAMPLES_PASSED);
		glBindFramebuffer(GL_FRAMEBUFFER, fbo[0]);
		glBeginQuery(GL_ANY_SAMPLES_PASSED, queries[4]);
		outside();
		glFlush();
		glBindFramebuffer(GL_FRAMEBUFFER, fbo[1]);
		outside();
		glEndQuery(GL_ANY_SAMPLES_PASSED);
		glFinish();
		if (glGetError() != GL_NO_ERROR)
			return fail("the draws with queries");

		int wrong_queries = 0;
		for (int q = 0; q < QUERIES; q++) {
			GLuint available = 0, result = 7;
			glGetQueryObjectuiv(queries[q], GL_QUERY_RESULT_AVAILABLE, &available);
			glGetQueryObjectuiv(queries[q], GL_QUERY_RESULT, &result);
			printf("gz25-oq: frame %d: query %d: available %u, result %u, want %u\n", frame,
			       q, available, result, want[q]);
			wrong_queries += result != want[q];
		}
		long bad = 0;
		for (int i = 0; i < 2; i++) {
			glBindFramebuffer(GL_FRAMEBUFFER, fbo[i]);
			bad += check_picture(pixels);
		}
		printf("gz25-oq: frame %d: %d of %d queries are wrong, %ld of %d pixels are wrong\n",
		       frame, wrong_queries, QUERIES, bad, 2 * WIDTH * HEIGHT);
		if (wrong_queries != 0 || bad != 0)
			status = 1;
	}
	if (status == 0)
		printf("gz25-oq: the queries and the pictures are exact\n");

	glDeleteQueries(QUERIES, queries);
	glDeleteBuffers(1, &vbo);
	glDeleteFramebuffers(2, fbo);
	glDeleteRenderbuffers(2, rb);
	eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
	eglDestroyContext(display, context);
	eglTerminate(display);
	printf("gz25-oq: done\n");
	return status;
}
