/*
 * The GLES 3.0 program of asahi GZ25e (hv/docs/plans/phase-asahi/
 * GZ25e-REPORT.md): a depth bias on a 16-bit depth buffer on Mesa's GL
 * driver for the AGX, the stored depth read back.
 *
 * A depth texture of GL_DEPTH_COMPONENT16, 64 by 48, is the depth
 * attachment of a framebuffer with an RGBA8 colour. For each case a quad
 * over the whole frame at window depth 0.5 is drawn with depth test
 * GL_ALWAYS, depth writes and glPolygonOffset(0, units). A second pass
 * reads every texel of the depth texture with texelFetch and writes it,
 * times 65535 and rounded, to an R32UI target, read back with
 * glReadPixels. The program prints the least and the greatest stored
 * value of each case, as `units U: depth MIN to MAX`; the host test holds
 * the reference (crates/vmlab-hv-tests/tests/s1_apple.rs).
 *
 * The quad is flat, so its slope is 0 and only the units move its depth.
 * Written for this repo (C1, D3); it copies nothing of Mesa.
 */
#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES3/gl3.h>
#include <stdint.h>
#include <stdio.h>

#ifndef EGL_PLATFORM_SURFACELESS_MESA
#define EGL_PLATFORM_SURFACELESS_MESA 0x31DD
#endif
#ifndef EGL_NO_CONFIG_KHR
#define EGL_NO_CONFIG_KHR ((EGLConfig)0)
#endif

#define WIDTH 64
#define HEIGHT 48

/* The units of each case: none, then 1/1024, -1/1024, 1/256 and 1. */
static const GLfloat units[] = { 0.0f, 1.0f / 1024.0f, -1.0f / 1024.0f, 1.0f / 256.0f, 1.0f };
#define CASES (int)(sizeof(units) / sizeof(units[0]))

static int fail(const char *what)
{
	printf("gz25e-bias: %s failed (EGL error 0x%x, GL error 0x%x)\n", what, eglGetError(),
	       glGetError());
	return 1;
}

static const GLfloat quad[] = { -1.0f, -1.0f, 1.0f, -1.0f, -1.0f, 1.0f, 1.0f, 1.0f };

static const char *draw_vs = "#version 300 es\n"
			     "in vec2 pos;\n"
			     "void main() { gl_Position = vec4(pos, 0.0, 1.0); }\n";
static const char *draw_fs = "#version 300 es\n"
			     "precision mediump float;\n"
			     "out vec4 o;\n"
			     "void main() { o = vec4(1.0, 0.0, 0.5, 1.0); }\n";
static const char *read_fs = "#version 300 es\n"
			     "precision highp float;\n"
			     "uniform highp sampler2D depth;\n"
			     "out highp uint o;\n"
			     "void main() {\n"
			     "  float d = texelFetch(depth, ivec2(gl_FragCoord.xy), 0).r;\n"
			     "  o = uint(d * 65535.0 + 0.5);\n"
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
		printf("gz25e-bias: a shader does not compile: %s\n", log);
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
	glBindAttribLocation(p, 0, "pos");
	glLinkProgram(p);
	GLint ok = 0;
	glGetProgramiv(p, GL_LINK_STATUS, &ok);
	return ok ? p : 0;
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
	printf("gz25e-bias: GL_RENDERER %s\n", (const char *)glGetString(GL_RENDERER));

	GLuint draw = program(draw_vs, draw_fs);
	GLuint read = program(draw_vs, read_fs);
	if (!draw || !read)
		return fail("the programs");

	/* The 16-bit depth texture and its framebuffer. */
	GLuint tex[2], fbo[2];
	glGenTextures(2, tex);
	glGenFramebuffers(2, fbo);
	glBindTexture(GL_TEXTURE_2D, tex[0]);
	glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
	glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
	glTexImage2D(GL_TEXTURE_2D, 0, GL_DEPTH_COMPONENT16, WIDTH, HEIGHT, 0, GL_DEPTH_COMPONENT,
		     GL_UNSIGNED_SHORT, NULL);
	GLuint colour;
	glGenRenderbuffers(1, &colour);
	glBindRenderbuffer(GL_RENDERBUFFER, colour);
	glRenderbufferStorage(GL_RENDERBUFFER, GL_RGBA8, WIDTH, HEIGHT);
	glBindFramebuffer(GL_FRAMEBUFFER, fbo[0]);
	glFramebufferRenderbuffer(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_RENDERBUFFER, colour);
	glFramebufferTexture2D(GL_FRAMEBUFFER, GL_DEPTH_ATTACHMENT, GL_TEXTURE_2D, tex[0], 0);
	if (glCheckFramebufferStatus(GL_FRAMEBUFFER) != GL_FRAMEBUFFER_COMPLETE)
		return fail("the depth framebuffer");
	/* The R32UI target of the read pass. */
	glBindTexture(GL_TEXTURE_2D, tex[1]);
	glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
	glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
	glTexStorage2D(GL_TEXTURE_2D, 1, GL_R32UI, WIDTH, HEIGHT);
	glBindFramebuffer(GL_FRAMEBUFFER, fbo[1]);
	glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, tex[1], 0);
	if (glCheckFramebufferStatus(GL_FRAMEBUFFER) != GL_FRAMEBUFFER_COMPLETE)
		return fail("the read framebuffer");

	glViewport(0, 0, WIDTH, HEIGHT);
	GLuint vbo;
	glGenBuffers(1, &vbo);
	glBindBuffer(GL_ARRAY_BUFFER, vbo);
	glBufferData(GL_ARRAY_BUFFER, sizeof(quad), quad, GL_STATIC_DRAW);
	glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 2 * sizeof(GLfloat), (void *)0);
	glEnableVertexAttribArray(0);
	glUseProgram(read);
	glUniform1i(glGetUniformLocation(read, "depth"), 0);

	static GLuint values[WIDTH * HEIGHT * 4];
	for (int c = 0; c < CASES; c++) {
		glBindFramebuffer(GL_FRAMEBUFFER, fbo[0]);
		glClearColor(0.0f, 0.0f, 0.0f, 1.0f);
		glClearDepthf(1.0f);
		glDepthMask(GL_TRUE);
		glClear(GL_COLOR_BUFFER_BIT | GL_DEPTH_BUFFER_BIT);
		glEnable(GL_DEPTH_TEST);
		glDepthFunc(GL_ALWAYS);
		glEnable(GL_POLYGON_OFFSET_FILL);
		glPolygonOffset(0.0f, units[c]);
		glUseProgram(draw);
		glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
		glDisable(GL_POLYGON_OFFSET_FILL);
		glDisable(GL_DEPTH_TEST);

		glBindFramebuffer(GL_FRAMEBUFFER, fbo[1]);
		glActiveTexture(GL_TEXTURE0);
		glBindTexture(GL_TEXTURE_2D, tex[0]);
		glUseProgram(read);
		glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
		glReadPixels(0, 0, WIDTH, HEIGHT, GL_RGBA_INTEGER, GL_UNSIGNED_INT, values);
		if (glGetError() != GL_NO_ERROR)
			return fail("a case");
		GLuint lo = values[0], hi = values[0];
		for (int i = 0; i < WIDTH * HEIGHT; i++) {
			GLuint v = values[i * 4];
			lo = v < lo ? v : lo;
			hi = v > hi ? v : hi;
		}
		printf("gz25e-bias: units %.8f: depth %u to %u\n", units[c], lo, hi);
	}

	glDeleteBuffers(1, &vbo);
	glDeleteFramebuffers(2, fbo);
	glDeleteTextures(2, tex);
	glDeleteRenderbuffers(1, &colour);
	eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
	eglDestroyContext(display, context);
	eglTerminate(display);
	printf("gz25e-bias: done\n");
	return 0;
}
