/*
 * The GL program of asahi GZ11 (hv/docs/plans/phase-asahi/GS1-GPU.md, row
 * GZ11): the known picture on the screen. It renders one fixed scene of 256
 * by 192 pixels with an OpenGL ES 2.0 context:
 *
 * 1. the colour cleared to a dark blue and the depth to 1.0;
 * 2. a quad on the left at depth 0.5 that samples a checkerboard texture of
 *    8 by 8 texels (nearest), its coordinates a varying;
 * 3. a triangle of smooth colours, red, green and blue at its corners, at
 *    depth 0.25, over part of the quad;
 * 4. a yellow quad at half alpha at depth 0.75, blended where it is in
 *    front (over the clear colour) and hidden by the depth test behind the
 *    quad and the triangle;
 * 5. a cyan quad at alpha 0.4 at depth 0.1, blended over the triangle.
 *
 * In the guest (no argument) it renders into an RGBA8 buffer object in the
 * GPU-tiled layout of GZ5 (GBM, imported into EGL) with a 16-bit depth
 * renderbuffer, five times, each frame timed from the first call to the
 * return of glFinish (GU3), reads the last one back with glReadPixels and
 * copies it into the middle of the framebuffer device /dev/fb0, the
 * `simple-framebuffer` of the boot framebuffer (N23). The screenshot of the
 * native frame protocol then shows it.
 *
 * Built with GZ11_WAYLAND (inside the Fedora guest, against Fedora's
 * libraries: GZ11c's L7), the framebuffer mode gives way to `--window
 * <seconds> [file]`, which draws the same scene into a window of 256 by
 * 192 pixels under the compositor through EGL on Wayland, an opaque XRGB
 * surface, one frame per eglSwapBuffers for the seconds given, and writes
 * the last frame as a PPM to the file given.
 *
 * With `--reference <file>` it renders the same scene into a texture of
 * the driver's own layout, needs no render node and no framebuffer device,
 * and writes the picture to the file as a binary PPM, top row first: the
 * reference picture, rendered on the host's software Vulkan through Mesa's
 * zink on lavapipe (hv/scripts/asahi-gz11-reference.sh).
 *
 * The picture is chosen so that a conforming rasteriser gives the same
 * pixels away from the edges (GX5): highp everywhere, a texture sampled
 * nearest, alpha that is a sum of halves and fifths.
 *
 * Built with GZ20 (row GZ20 of GS1-GPU.md, the proof of GS2) the same
 * source is the program `gz20-scene`: an OpenGL ES 3.2 context and another
 * fixed scene of 256 by 192 pixels, in the same three modes (the guest's
 * framebuffer, the Wayland window, the reference). Each frame:
 *
 * 1. a compute shader fills an RGBA8 image of 32 by 24 texels by
 *    imageStore (8 by 8 blocks of a two-tone pattern over a ramp of red and
 *    green), and a glMemoryBarrier makes it a texture for the draws;
 * 2. the colour is cleared to a dark blue (no depth buffer);
 * 3. a quad of two triangles on the left whose vertex shader moves and
 *    scales a unit square and computes its texture coordinates, captured by
 *    transform feedback (gl_Position and the coordinates, interleaved)
 *    inside a GL_TRANSFORM_FEEDBACK_PRIMITIVES_WRITTEN query, and drawn
 *    with the image sampled nearest;
 * 4. the captured buffer drawn again as the vertex buffer of a second quad
 *    moved right, its texels swizzled (green, blue, red), so the middle
 *    quad is there only if the capture was;
 * 5. one patch of four control points in the quads domain, tessellated at
 *    fixed levels (outer 2, 8, 2, 8, inner 8, 2) and bent by the
 *    evaluation shader into a half ring on the right whose arcs are eight
 *    chords, its colour by the radius.
 *
 * In the guest every frame must read back the same as the first, and after
 * each the captured buffer must hold the six vertices exactly and the
 * query read 2. Each frame is timed from the dispatch to the return of
 * glFinish (GU12). Written for this repo (C1, D3); it copies nothing of
 * Mesa.
 */
#include <EGL/egl.h>
#include <EGL/eglext.h>
#ifdef GZ20
#include <GLES3/gl32.h>
#define NAME "gz20-scene"
#else
#include <GLES2/gl2.h>
#define NAME "gz11-scene"
#endif
#include <GLES2/gl2ext.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#ifdef GZ11_WAYLAND
#include <wayland-client.h>
#include <wayland-egl.h>

#include "xdg-shell-client-protocol.h"
#else
#include <gbm.h>
#include <linux/fb.h>
#include <sys/ioctl.h>
#include <sys/mman.h>

#include "drm-uapi/drm_fourcc.h"
#endif

#ifndef EGL_PLATFORM_SURFACELESS_MESA
#define EGL_PLATFORM_SURFACELESS_MESA 0x31DD
#endif
#ifndef DRM_FORMAT_MOD_APPLE_GPU_TILED
#define DRM_FORMAT_MOD_APPLE_GPU_TILED 0x0c00000000000001ULL
#endif
#ifndef EGL_NO_CONFIG_KHR
#define EGL_NO_CONFIG_KHR ((EGLConfig)0)
#endif

#ifdef GZ20
/* OpenGL ES 3.2: EGL_CONTEXT_MAJOR_VERSION is EGL_CONTEXT_CLIENT_VERSION. */
#define CONTEXT_VERSION EGL_CONTEXT_CLIENT_VERSION, 3, 0x30FB, 2
#define RENDERABLE 0x40 /* EGL_OPENGL_ES3_BIT */
#else
#define CONTEXT_VERSION EGL_CONTEXT_CLIENT_VERSION, 2
#define RENDERABLE EGL_OPENGL_ES2_BIT
#endif

#define WIDTH 256
#define HEIGHT 192
#define FRAMES 5

static int fail(const char *what)
{
	printf(NAME ": %s failed (EGL error 0x%x, GL error 0x%x)\n", what,
	       eglGetError(), glGetError());
	return 1;
}

static uint64_t now_us(void)
{
	struct timespec t;
	clock_gettime(CLOCK_MONOTONIC, &t);
	return (uint64_t)t.tv_sec * 1000000u + (uint64_t)t.tv_nsec / 1000u;
}

#ifndef GZ20
static const char *vs_colour =
	"attribute vec3 pos;\n"
	"attribute vec4 colour;\n"
	"varying highp vec4 v_colour;\n"
	"void main() { v_colour = colour; gl_Position = vec4(pos, 1.0); }\n";
static const char *fs_colour =
	"precision highp float;\n"
	"varying highp vec4 v_colour;\n"
	"void main() { gl_FragColor = v_colour; }\n";
static const char *vs_texture =
	"attribute vec3 pos;\n"
	"attribute vec2 uv;\n"
	"varying highp vec2 v_uv;\n"
	"void main() { v_uv = uv; gl_Position = vec4(pos, 1.0); }\n";
static const char *fs_texture =
	"precision highp float;\n"
	"uniform sampler2D tex;\n"
	"varying highp vec2 v_uv;\n"
	"void main() { gl_FragColor = texture2D(tex, v_uv); }\n";

/* x, y, z (clip space, z from -1 to 1 is depth 0 to 1), u, v: two
 * triangles. */
static const GLfloat textured_quad[] = {
	-0.9f, -0.8f, 0.0f, 0.0f, 0.0f,
	0.1f, -0.8f, 0.0f, 1.0f, 0.0f,
	0.1f, 0.8f, 0.0f, 1.0f, 1.0f,
	-0.9f, -0.8f, 0.0f, 0.0f, 0.0f,
	0.1f, 0.8f, 0.0f, 1.0f, 1.0f,
	-0.9f, 0.8f, 0.0f, 0.0f, 1.0f,
};

/* x, y, z, r, g, b, a. */
static const GLfloat smooth_triangle[] = {
	-0.4f, -0.7f, -0.5f, 1.0f, 0.0f, 0.0f, 1.0f,
	0.8f, -0.6f, -0.5f, 0.0f, 1.0f, 0.0f, 1.0f,
	0.2f, 0.85f, -0.5f, 0.0f, 0.0f, 1.0f, 1.0f,
};

#define QUAD(x0, y0, x1, y1, z, r, g, b, a)                         \
	x0, y0, z, r, g, b, a, x1, y0, z, r, g, b, a, x1, y1, z, r, g, b, a, \
	x0, y0, z, r, g, b, a, x1, y1, z, r, g, b, a, x0, y1, z, r, g, b, a

static const GLfloat yellow_quad[] = {
	QUAD(-0.2f, -0.95f, 0.95f, 0.2f, 0.5f, 1.0f, 0.9f, 0.1f, 0.5f),
};
static const GLfloat cyan_quad[] = {
	QUAD(0.3f, 0.1f, 0.7f, 0.6f, -0.8f, 0.0f, 0.8f, 1.0f, 0.4f),
};
#endif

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
		printf(NAME ": the shader does not compile: %s\n", log);
		return 0;
	}
	return s;
}

#ifndef GZ20
static GLuint program(const char *vs_source, const char *fs_source, const char *second)
{
	GLuint vs = shader(GL_VERTEX_SHADER, vs_source);
	GLuint fs = shader(GL_FRAGMENT_SHADER, fs_source);
	if (!vs || !fs)
		return 0;
	GLuint p = glCreateProgram();
	glAttachShader(p, vs);
	glAttachShader(p, fs);
	glBindAttribLocation(p, 0, "pos");
	glBindAttribLocation(p, 1, second);
	glLinkProgram(p);
	GLint ok = 0;
	glGetProgramiv(p, GL_LINK_STATUS, &ok);
	if (!ok) {
		printf(NAME ": the program does not link\n");
		return 0;
	}
	return p;
}

struct scene {
	GLuint colour, textured, checker;
	GLuint vbo[4];
};

static int scene_setup(struct scene *s)
{
	s->colour = program(vs_colour, fs_colour, "colour");
	s->textured = program(vs_texture, fs_texture, "uv");
	if (!s->colour || !s->textured)
		return 0;
	static uint8_t texels[8 * 8 * 4];
	for (int y = 0; y < 8; y++)
		for (int x = 0; x < 8; x++) {
			uint8_t *t = &texels[(y * 8 + x) * 4];
			int light = (x + y) % 2 == 0;
			t[0] = light ? 230 : 230;
			t[1] = light ? 230 : 120;
			t[2] = light ? 230 : 30;
			t[3] = 255;
		}
	glGenTextures(1, &s->checker);
	glBindTexture(GL_TEXTURE_2D, s->checker);
	glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA, 8, 8, 0, GL_RGBA, GL_UNSIGNED_BYTE, texels);
	glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
	glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
	glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
	glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
	glGenBuffers(4, s->vbo);
	const void *data[4] = { textured_quad, smooth_triangle, yellow_quad, cyan_quad };
	const GLsizeiptr sizes[4] = { sizeof(textured_quad), sizeof(smooth_triangle),
				      sizeof(yellow_quad), sizeof(cyan_quad) };
	for (int i = 0; i < 4; i++) {
		glBindBuffer(GL_ARRAY_BUFFER, s->vbo[i]);
		glBufferData(GL_ARRAY_BUFFER, sizes[i], data[i], GL_STATIC_DRAW);
	}
	return glGetError() == GL_NO_ERROR;
}

static void draw_colour(const struct scene *s, int i, GLsizei count)
{
	glUseProgram(s->colour);
	glBindBuffer(GL_ARRAY_BUFFER, s->vbo[i]);
	glVertexAttribPointer(0, 3, GL_FLOAT, GL_FALSE, 7 * sizeof(GLfloat), 0);
	glVertexAttribPointer(1, 4, GL_FLOAT, GL_FALSE, 7 * sizeof(GLfloat),
			      (const void *)(3 * sizeof(GLfloat)));
	glDrawArrays(GL_TRIANGLES, 0, count);
}

/* The scene into the framebuffer bound, which is WIDTH by HEIGHT. */
static void scene_draw(const struct scene *s)
{
	glViewport(0, 0, WIDTH, HEIGHT);
	glClearColor(0.1f, 0.12f, 0.2f, 1.0f);
	glClearDepthf(1.0f);
	glDepthMask(GL_TRUE);
	glClear(GL_COLOR_BUFFER_BIT | GL_DEPTH_BUFFER_BIT);
	glEnable(GL_DEPTH_TEST);
	glDepthFunc(GL_LESS);
	glDisable(GL_BLEND);
	glEnableVertexAttribArray(0);
	glEnableVertexAttribArray(1);

	glUseProgram(s->textured);
	glActiveTexture(GL_TEXTURE0);
	glBindTexture(GL_TEXTURE_2D, s->checker);
	glUniform1i(glGetUniformLocation(s->textured, "tex"), 0);
	glBindBuffer(GL_ARRAY_BUFFER, s->vbo[0]);
	glVertexAttribPointer(0, 3, GL_FLOAT, GL_FALSE, 5 * sizeof(GLfloat), 0);
	glVertexAttribPointer(1, 2, GL_FLOAT, GL_FALSE, 5 * sizeof(GLfloat),
			      (const void *)(3 * sizeof(GLfloat)));
	glDrawArrays(GL_TRIANGLES, 0, 6);

	draw_colour(s, 1, 3);

	glEnable(GL_BLEND);
	glBlendFunc(GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA);
	glDepthMask(GL_FALSE);
	draw_colour(s, 2, 6);
	draw_colour(s, 3, 6);
	glDepthMask(GL_TRUE);
	glDisable(GL_BLEND);
}

/* Nothing to check after a frame of GZ11's scene. */
static int scene_check(const struct scene *s)
{
	return 1;
}
#else
#define TEX_W 32
#define TEX_H 24
/* Floats a captured vertex: gl_Position (4) and v_uv (2). */
#define CAPTURED 6
#define VERTICES 6

static const char *cs_fill =
	"#version 320 es\n"
	"layout(local_size_x = 8, local_size_y = 8) in;\n"
	"layout(rgba8, binding = 0) writeonly uniform highp image2D img;\n"
	"void main() {\n"
	"    ivec2 p = ivec2(gl_GlobalInvocationID.xy);\n"
	"    float b = ((p.x / 8 + p.y / 8) % 2 == 0) ? 1.0 : 0.25;\n"
	"    imageStore(img, p, vec4(float(p.x * 8) / 255.0, float(p.y * 10) / 255.0, b, 1.0));\n"
	"}\n";
/* The unit square moved and scaled; the texture coordinates computed. */
static const char *vs_capture =
	"#version 320 es\n"
	"in vec2 pos;\n"
	"uniform vec2 scale;\n"
	"uniform vec2 offset;\n"
	"out highp vec2 v_uv;\n"
	"void main() {\n"
	"    v_uv = pos * 0.5 + 0.5;\n"
	"    gl_Position = vec4(pos * scale + offset, 0.0, 1.0);\n"
	"}\n";
static const char *fs_capture =
	"#version 320 es\n"
	"precision highp float;\n"
	"uniform highp sampler2D tex;\n"
	"in highp vec2 v_uv;\n"
	"out vec4 o;\n"
	"void main() { o = texture(tex, v_uv); }\n";
/* The captured vertices drawn again, moved right. */
static const char *vs_replay =
	"#version 320 es\n"
	"in vec4 pos;\n"
	"in vec2 uv;\n"
	"out highp vec2 v_uv;\n"
	"void main() { v_uv = uv; gl_Position = pos + vec4(0.5625, 0.0, 0.0, 0.0); }\n";
static const char *fs_replay =
	"#version 320 es\n"
	"precision highp float;\n"
	"uniform highp sampler2D tex;\n"
	"in highp vec2 v_uv;\n"
	"out vec4 o;\n"
	"void main() { vec4 t = texture(tex, v_uv); o = vec4(t.g, t.b, t.r, 1.0); }\n";
static const char *vs_patch =
	"#version 320 es\n"
	"in vec2 pos;\n"
	"void main() { gl_Position = vec4(pos, 0.0, 1.0); }\n";
static const char *tcs_patch =
	"#version 320 es\n"
	"layout(vertices = 4) out;\n"
	"void main() {\n"
	"    gl_out[gl_InvocationID].gl_Position = gl_in[gl_InvocationID].gl_Position;\n"
	"    if (gl_InvocationID == 0) {\n"
	"        gl_TessLevelOuter[0] = 2.0;\n"
	"        gl_TessLevelOuter[1] = 8.0;\n"
	"        gl_TessLevelOuter[2] = 2.0;\n"
	"        gl_TessLevelOuter[3] = 8.0;\n"
	"        gl_TessLevelInner[0] = 8.0;\n"
	"        gl_TessLevelInner[1] = 2.0;\n"
	"    }\n"
	"}\n";
/* u is the angle over half a turn, v the radius from 16 to 44 pixels,
 * around the pixel (204, 60) of the picture. */
static const char *tes_patch =
	"#version 320 es\n"
	"layout(quads, equal_spacing, ccw) in;\n"
	"out highp float f_v;\n"
	"void main() {\n"
	"    vec4 a = mix(gl_in[0].gl_Position, gl_in[1].gl_Position, gl_TessCoord.x);\n"
	"    vec4 b = mix(gl_in[3].gl_Position, gl_in[2].gl_Position, gl_TessCoord.x);\n"
	"    vec4 p = mix(a, b, gl_TessCoord.y);\n"
	"    float angle = p.x * 3.14159265;\n"
	"    float radius = 16.0 + 28.0 * p.y;\n"
	"    f_v = p.y;\n"
	"    gl_Position = vec4(0.59375 + radius * cos(angle) / 128.0,\n"
	"                       -0.375 + radius * sin(angle) / 96.0, 0.0, 1.0);\n"
	"}\n";
static const char *fs_patch =
	"#version 320 es\n"
	"precision highp float;\n"
	"in highp float f_v;\n"
	"out vec4 o;\n"
	"void main() { o = vec4(0.25 + 0.5 * f_v, 0.875 - 0.5 * f_v, 0.5, 1.0); }\n";

/* The unit square as two triangles, and the patch's corners. */
static const GLfloat square[VERTICES * 2] = {
	-1.0f, -1.0f, 1.0f, -1.0f, 1.0f, 1.0f,
	-1.0f, -1.0f, 1.0f, 1.0f, -1.0f, 1.0f,
};
static const GLfloat corners[4 * 2] = {
	0.0f, 0.0f, 1.0f, 0.0f, 1.0f, 1.0f, 0.0f, 1.0f,
};
/* The left quad: x from -0.9375 to -0.4375 (64 pixels, 2 a texel), y from
 * -0.25 to 0.25 (48 pixels, 2 a texel). */
static const GLfloat capture_scale[2] = { 0.25f, 0.25f };
static const GLfloat capture_offset[2] = { -0.6875f, 0.0f };
/* The words after the captured vertices, which the capture must not touch. */
#define PATTERN 0x5a5a5a5au
#define SPARE 6

/* A program of the shaders in `sources`, one for each kind in `kinds`, the
 * attribute `pos` at 0 and `uv` at 1; with `varyings`, captured
 * interleaved. */
static GLuint program(const GLenum *kinds, const char *const *sources, int count,
		      const char *const *varyings, int captured)
{
	GLuint p = glCreateProgram();
	for (int i = 0; i < count; i++) {
		GLuint s = shader(kinds[i], sources[i]);
		if (!s)
			return 0;
		glAttachShader(p, s);
	}
	glBindAttribLocation(p, 0, "pos");
	glBindAttribLocation(p, 1, "uv");
	if (captured)
		glTransformFeedbackVaryings(p, captured, varyings, GL_INTERLEAVED_ATTRIBS);
	glLinkProgram(p);
	GLint ok = 0;
	glGetProgramiv(p, GL_LINK_STATUS, &ok);
	if (!ok) {
		char log[1024];
		glGetProgramInfoLog(p, sizeof(log), NULL, log);
		printf(NAME ": a program does not link: %s\n", log);
		return 0;
	}
	return p;
}

struct scene {
	GLuint fill, capture, replay, patch;
	GLuint image, square, corners, captured, query;
};

static int scene_setup(struct scene *s)
{
	const GLenum cs[] = { GL_COMPUTE_SHADER };
	const GLenum vf[] = { GL_VERTEX_SHADER, GL_FRAGMENT_SHADER };
	const GLenum tess[] = { GL_VERTEX_SHADER, GL_TESS_CONTROL_SHADER,
				GL_TESS_EVALUATION_SHADER, GL_FRAGMENT_SHADER };
	const char *fill[] = { cs_fill };
	const char *capture[] = { vs_capture, fs_capture };
	const char *replay[] = { vs_replay, fs_replay };
	const char *patch[] = { vs_patch, tcs_patch, tes_patch, fs_patch };
	const char *varyings[] = { "gl_Position", "v_uv" };
	s->fill = program(cs, fill, 1, NULL, 0);
	s->capture = program(vf, capture, 2, varyings, 2);
	s->replay = program(vf, replay, 2, NULL, 0);
	s->patch = program(tess, patch, 4, NULL, 0);
	if (!s->fill || !s->capture || !s->replay || !s->patch)
		return 0;
	glGenTextures(1, &s->image);
	glBindTexture(GL_TEXTURE_2D, s->image);
	glTexStorage2D(GL_TEXTURE_2D, 1, GL_RGBA8, TEX_W, TEX_H);
	glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
	glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
	glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
	glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
	glGenBuffers(1, &s->square);
	glBindBuffer(GL_ARRAY_BUFFER, s->square);
	glBufferData(GL_ARRAY_BUFFER, sizeof(square), square, GL_STATIC_DRAW);
	glGenBuffers(1, &s->corners);
	glBindBuffer(GL_ARRAY_BUFFER, s->corners);
	glBufferData(GL_ARRAY_BUFFER, sizeof(corners), corners, GL_STATIC_DRAW);
	glGenBuffers(1, &s->captured);
	glBindBuffer(GL_ARRAY_BUFFER, s->captured);
	glBufferData(GL_ARRAY_BUFFER, (VERTICES * CAPTURED + SPARE) * 4, NULL, GL_DYNAMIC_COPY);
	glBindBuffer(GL_ARRAY_BUFFER, 0);
	glGenQueries(1, &s->query);
	return glGetError() == GL_NO_ERROR;
}

/* The scene into the framebuffer bound, which is WIDTH by HEIGHT. */
static void scene_draw(const struct scene *s)
{
	/* The captured buffer filled with the pattern, so that the check sees
	 * what this frame's capture wrote. */
	static uint32_t fill[VERTICES * CAPTURED + SPARE];
	for (unsigned i = 0; i < sizeof(fill) / 4; i++)
		fill[i] = PATTERN;
	glBindBuffer(GL_ARRAY_BUFFER, s->captured);
	glBufferSubData(GL_ARRAY_BUFFER, 0, sizeof(fill), fill);

	glUseProgram(s->fill);
	glBindImageTexture(0, s->image, 0, GL_FALSE, 0, GL_WRITE_ONLY, GL_RGBA8);
	glDispatchCompute(TEX_W / 8, TEX_H / 8, 1);
	glMemoryBarrier(GL_TEXTURE_FETCH_BARRIER_BIT);

	glViewport(0, 0, WIDTH, HEIGHT);
	glClearColor(0.1f, 0.12f, 0.2f, 1.0f);
	glClear(GL_COLOR_BUFFER_BIT | GL_DEPTH_BUFFER_BIT);
	glDisable(GL_DEPTH_TEST);
	glDisable(GL_BLEND);
	glActiveTexture(GL_TEXTURE0);
	glBindTexture(GL_TEXTURE_2D, s->image);

	glUseProgram(s->capture);
	glUniform1i(glGetUniformLocation(s->capture, "tex"), 0);
	glUniform2fv(glGetUniformLocation(s->capture, "scale"), 1, capture_scale);
	glUniform2fv(glGetUniformLocation(s->capture, "offset"), 1, capture_offset);
	glBindBuffer(GL_ARRAY_BUFFER, s->square);
	glEnableVertexAttribArray(0);
	glDisableVertexAttribArray(1);
	glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, 0);
	glBindBufferBase(GL_TRANSFORM_FEEDBACK_BUFFER, 0, s->captured);
	glBeginQuery(GL_TRANSFORM_FEEDBACK_PRIMITIVES_WRITTEN, s->query);
	glBeginTransformFeedback(GL_TRIANGLES);
	glDrawArrays(GL_TRIANGLES, 0, VERTICES);
	glEndTransformFeedback();
	glEndQuery(GL_TRANSFORM_FEEDBACK_PRIMITIVES_WRITTEN);
	glBindBufferBase(GL_TRANSFORM_FEEDBACK_BUFFER, 0, 0);

	glUseProgram(s->replay);
	glUniform1i(glGetUniformLocation(s->replay, "tex"), 0);
	glBindBuffer(GL_ARRAY_BUFFER, s->captured);
	glEnableVertexAttribArray(1);
	glVertexAttribPointer(0, 4, GL_FLOAT, GL_FALSE, CAPTURED * 4, 0);
	glVertexAttribPointer(1, 2, GL_FLOAT, GL_FALSE, CAPTURED * 4, (const void *)(4 * 4));
	glDrawArrays(GL_TRIANGLES, 0, VERTICES);

	glUseProgram(s->patch);
	glDisableVertexAttribArray(1);
	glBindBuffer(GL_ARRAY_BUFFER, s->corners);
	glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, 0);
	glPatchParameteri(GL_PATCH_VERTICES, 4);
	glDrawArrays(GL_PATCHES, 0, 4);
	glBindBuffer(GL_ARRAY_BUFFER, 0);
}

/* After a frame: the captured buffer holds the six vertices exactly and
 * the pattern after them, and the query reads 2. */
static int scene_check(const struct scene *s)
{
	GLuint primitives = 0;
	glGetQueryObjectuiv(s->query, GL_QUERY_RESULT, &primitives);
	glBindBuffer(GL_ARRAY_BUFFER, s->captured);
	const GLsizeiptr size = (VERTICES * CAPTURED + SPARE) * 4;
	const uint32_t *words = glMapBufferRange(GL_ARRAY_BUFFER, 0, size, GL_MAP_READ_BIT);
	if (!words)
		return fail("glMapBufferRange of the captured buffer"), 0;
	int wrong = 0;
	for (int v = 0; v < VERTICES; v++) {
		const float x = square[2 * v], y = square[2 * v + 1];
		const float want[CAPTURED] = {
			x * capture_scale[0] + capture_offset[0],
			y * capture_scale[1] + capture_offset[1],
			0.0f, 1.0f, x * 0.5f + 0.5f, y * 0.5f + 0.5f,
		};
		float got[CAPTURED];
		memcpy(got, &words[v * CAPTURED], sizeof(got));
		for (int i = 0; i < CAPTURED; i++)
			if (got[i] != want[i]) {
				if (wrong < 8)
					printf(NAME ": captured vertex %d word %d is %g, not %g\n", v, i,
					       got[i], want[i]);
				wrong++;
			}
	}
	for (int i = VERTICES * CAPTURED; i < VERTICES * CAPTURED + SPARE; i++)
		if (words[i] != PATTERN) {
			printf(NAME ": the word %d after the capture is 0x%08x\n", i, words[i]);
			wrong++;
		}
	glUnmapBuffer(GL_ARRAY_BUFFER);
	glBindBuffer(GL_ARRAY_BUFFER, 0);
	if (primitives != 2) {
		printf(NAME ": the query read %u primitives, not 2\n", primitives);
		wrong++;
	}
	return wrong == 0 && glGetError() == GL_NO_ERROR;
}
#endif

static int read_back(uint8_t *pixels)
{
	memset(pixels, 0x5a, WIDTH * HEIGHT * 4);
	glReadPixels(0, 0, WIDTH, HEIGHT, GL_RGBA, GL_UNSIGNED_BYTE, pixels);
	return glGetError() == GL_NO_ERROR;
}

static EGLDisplay display_and_context(EGLContext *context)
{
	PFNEGLGETPLATFORMDISPLAYEXTPROC get_display =
		(PFNEGLGETPLATFORMDISPLAYEXTPROC)eglGetProcAddress("eglGetPlatformDisplayEXT");
	if (!get_display)
		return fail("eglGetPlatformDisplayEXT"), EGL_NO_DISPLAY;
	EGLDisplay display = get_display(EGL_PLATFORM_SURFACELESS_MESA, EGL_DEFAULT_DISPLAY, NULL);
	EGLint major, minor;
	if (display == EGL_NO_DISPLAY || !eglInitialize(display, &major, &minor))
		return fail("eglInitialize"), EGL_NO_DISPLAY;
	if (!eglBindAPI(EGL_OPENGL_ES_API))
		return fail("eglBindAPI"), EGL_NO_DISPLAY;
	const EGLint attributes[] = { CONTEXT_VERSION, EGL_NONE };
	*context = eglCreateContext(display, EGL_NO_CONFIG_KHR, EGL_NO_CONTEXT, attributes);
	if (*context == EGL_NO_CONTEXT)
		return fail("eglCreateContext"), EGL_NO_DISPLAY;
	if (!eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, *context))
		return fail("eglMakeCurrent"), EGL_NO_DISPLAY;
	printf(NAME ": GL_RENDERER %s\n", (const char *)glGetString(GL_RENDERER));
	printf(NAME ": GL_VERSION %s\n", (const char *)glGetString(GL_VERSION));
	return display;
}

/* The depth renderbuffer of the framebuffer bound, and its completeness. */
static int attach_depth(void)
{
	GLuint depth;
	glGenRenderbuffers(1, &depth);
	glBindRenderbuffer(GL_RENDERBUFFER, depth);
	glRenderbufferStorage(GL_RENDERBUFFER, GL_DEPTH_COMPONENT16, WIDTH, HEIGHT);
	glFramebufferRenderbuffer(GL_FRAMEBUFFER, GL_DEPTH_ATTACHMENT, GL_RENDERBUFFER, depth);
	return glCheckFramebufferStatus(GL_FRAMEBUFFER) == GL_FRAMEBUFFER_COMPLETE;
}

/* A read-back as a binary PPM, top row first. */
static int write_ppm(const char *path, const uint8_t *pixels)
{
	FILE *f = fopen(path, "wb");
	if (!f)
		return 0;
	fprintf(f, "P6\n%d %d\n255\n", WIDTH, HEIGHT);
	for (int row = HEIGHT - 1; row >= 0; row--)
		for (int x = 0; x < WIDTH; x++)
			fwrite(&pixels[(row * WIDTH + x) * 4], 1, 3, f);
	return fclose(f) == 0;
}

/* The reference: the scene in a texture of the driver's layout, to a PPM. */
static int reference(const char *path)
{
	EGLContext context;
	EGLDisplay display = display_and_context(&context);
	if (display == EGL_NO_DISPLAY)
		return 1;
	struct scene s;
	if (!scene_setup(&s))
		return fail("the scene");
	GLuint texture, framebuffer;
	glGenTextures(1, &texture);
	glBindTexture(GL_TEXTURE_2D, texture);
	glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA, WIDTH, HEIGHT, 0, GL_RGBA, GL_UNSIGNED_BYTE, NULL);
	glGenFramebuffers(1, &framebuffer);
	glBindFramebuffer(GL_FRAMEBUFFER, framebuffer);
	glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, texture, 0);
	if (!attach_depth())
		return fail("the framebuffer");
	scene_draw(&s);
	glFinish();
	if (!scene_check(&s))
		return fail("the check of the frame");
	static uint8_t pixels[WIDTH * HEIGHT * 4];
	if (!read_back(pixels))
		return fail("glReadPixels");
	if (!write_ppm(path, pixels))
		return fail("the reference file");
	printf(NAME ": the reference of %d by %d is %s\n", WIDTH, HEIGHT, path);
	eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
	eglDestroyContext(display, context);
	eglTerminate(display);
	printf(NAME ": done\n");
	return 0;
}

#ifndef GZ11_WAYLAND
/* An 8-bit channel in the framebuffer's field for it: m1n1 hands Linux
 * x2r10g10b10 once it has set the mode through the DCP, x8r8g8b8 before. */
static uint32_t channel(uint8_t value, const struct fb_bitfield *field)
{
	uint32_t max = (1u << field->length) - 1;
	return ((value * max + 127) / 255) << field->offset;
}

/* The read-back into the middle of /dev/fb0, top row first. */
static int to_framebuffer(const uint8_t *pixels)
{
	int fb = open("/dev/fb0", O_RDWR | O_CLOEXEC);
	if (fb < 0)
		return fail("open /dev/fb0");
	struct fb_var_screeninfo var;
	struct fb_fix_screeninfo fix;
	if (ioctl(fb, FBIOGET_VSCREENINFO, &var) < 0 || ioctl(fb, FBIOGET_FSCREENINFO, &fix) < 0)
		return fail("the framebuffer's geometry");
	printf(NAME ": /dev/fb0 is %s, %u by %u, %u bits, stride %u, red %u at %u, green %u at %u, blue %u at %u\n",
	       fix.id, var.xres, var.yres, var.bits_per_pixel, fix.line_length, var.red.length,
	       var.red.offset, var.green.length, var.green.offset, var.blue.length,
	       var.blue.offset);
	if (var.bits_per_pixel != 32 || var.xres < WIDTH || var.yres < HEIGHT ||
	    var.red.length < 8 || var.green.length < 8 || var.blue.length < 8)
		return fail("a framebuffer of 32 bits that the picture fits");
	uint8_t *map = mmap(NULL, fix.smem_len, PROT_READ | PROT_WRITE, MAP_SHARED, fb, 0);
	if (map == MAP_FAILED)
		return fail("mmap /dev/fb0");
	unsigned x0 = (var.xres - WIDTH) / 2, y0 = (var.yres - HEIGHT) / 2;
	uint64_t started = now_us();
	for (int row = 0; row < HEIGHT; row++) {
		const uint8_t *src = &pixels[(HEIGHT - 1 - row) * WIDTH * 4];
		uint32_t *dst = (uint32_t *)(map + (size_t)(y0 + row) * fix.line_length) + x0;
		for (int x = 0; x < WIDTH; x++)
			dst[x] = channel(src[4 * x], &var.red) |
				 channel(src[4 * x + 1], &var.green) |
				 channel(src[4 * x + 2], &var.blue);
	}
	msync(map, fix.smem_len, MS_SYNC);
	printf(NAME ": the picture is at (%u, %u) of /dev/fb0, %d by %d, copied in %llu us\n",
	       x0, y0, WIDTH, HEIGHT, (unsigned long long)(now_us() - started));
	munmap(map, fix.smem_len);
	close(fb);
	return 0;
}

static int guest(void)
{
	int node = open("/dev/dri/renderD128", O_RDWR | O_CLOEXEC);
	if (node < 0)
		return fail("open /dev/dri/renderD128");
	struct gbm_device *gbm = gbm_create_device(node);
	if (!gbm)
		return fail("gbm_create_device");
	EGLContext context;
	EGLDisplay display = display_and_context(&context);
	if (display == EGL_NO_DISPLAY)
		return 1;
	PFNEGLCREATEIMAGEKHRPROC create_image =
		(PFNEGLCREATEIMAGEKHRPROC)eglGetProcAddress("eglCreateImageKHR");
	PFNGLEGLIMAGETARGETTEXTURE2DOESPROC target_texture =
		(PFNGLEGLIMAGETARGETTEXTURE2DOESPROC)eglGetProcAddress(
			"glEGLImageTargetTexture2DOES");
	if (!create_image || !target_texture)
		return fail("the EGL image entry points");
	const uint64_t tiled = DRM_FORMAT_MOD_APPLE_GPU_TILED;
	struct gbm_bo *bo = gbm_bo_create_with_modifiers2(
		gbm, WIDTH, HEIGHT, GBM_FORMAT_ABGR8888, &tiled, 1, GBM_BO_USE_RENDERING);
	if (!bo)
		return fail("gbm_bo_create_with_modifiers2");
	uint64_t modifier = gbm_bo_get_modifier(bo);
	int fd = gbm_bo_get_fd(bo);
	printf(NAME ": modifier 0x%llx, stride %u\n", (unsigned long long)modifier,
	       gbm_bo_get_stride(bo));
	if (modifier != tiled || fd < 0)
		return fail("the buffer's modifier");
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
	if (image == EGL_NO_IMAGE_KHR)
		return fail("eglCreateImageKHR");
	struct scene s;
	if (!scene_setup(&s))
		return fail("the scene");
	GLuint texture, framebuffer;
	glGenTextures(1, &texture);
	glBindTexture(GL_TEXTURE_2D, texture);
	target_texture(GL_TEXTURE_2D, image);
	glGenFramebuffers(1, &framebuffer);
	glBindFramebuffer(GL_FRAMEBUFFER, framebuffer);
	glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, texture, 0);
	if (!attach_depth())
		return fail("the framebuffer");
	static uint8_t pixels[WIDTH * HEIGHT * 4], first[WIDTH * HEIGHT * 4];
	uint64_t best = UINT64_MAX;
	int changed = 0;
	for (int frame = 1; frame <= FRAMES; frame++) {
		uint64_t started = now_us();
		scene_draw(&s);
		glFinish();
		uint64_t drawn = now_us();
		if (!read_back(pixels))
			return fail("glReadPixels");
		uint64_t read = now_us();
		if (!scene_check(&s))
			return fail("the check of the frame");
		int differ = 0;
		if (frame == 1)
			memcpy(first, pixels, sizeof(first));
		for (int i = 0; i < WIDTH * HEIGHT; i++)
			differ += memcmp(&pixels[4 * i], &first[4 * i], 3) != 0;
		changed |= differ != 0;
		printf(NAME ": frame %d: draws to glFinish %llu us, glReadPixels %llu us, %d pixels differ from frame 1\n",
		       frame, (unsigned long long)(drawn - started), (unsigned long long)(read - drawn),
		       differ);
		if (frame > 1 && drawn - started < best)
			best = drawn - started;
	}
	if (changed)
		return fail("the same picture in every frame");
	printf(NAME ": the fastest frame after the first took %llu us\n",
	       (unsigned long long)best);
	if (to_framebuffer(pixels))
		return 1;
	printf(NAME ": done\n");
	return 0;
}

#else
#ifndef EGL_PLATFORM_WAYLAND_KHR
#define EGL_PLATFORM_WAYLAND_KHR 0x31D8
#endif

struct window {
	struct wl_compositor *compositor;
	struct xdg_wm_base *wm;
	int configured, closed;
};

static void wm_ping(void *data, struct xdg_wm_base *wm, uint32_t serial)
{
	xdg_wm_base_pong(wm, serial);
}

static const struct xdg_wm_base_listener wm_listener = { .ping = wm_ping };

static void global(void *data, struct wl_registry *registry, uint32_t name,
		   const char *interface, uint32_t version)
{
	struct window *w = data;
	if (strcmp(interface, wl_compositor_interface.name) == 0) {
		w->compositor = wl_registry_bind(registry, name, &wl_compositor_interface, 1);
	} else if (strcmp(interface, xdg_wm_base_interface.name) == 0) {
		w->wm = wl_registry_bind(registry, name, &xdg_wm_base_interface, 1);
		xdg_wm_base_add_listener(w->wm, &wm_listener, w);
	}
}

static void global_remove(void *data, struct wl_registry *registry, uint32_t name)
{
}

static const struct wl_registry_listener registry_listener = {
	.global = global,
	.global_remove = global_remove,
};

static void surface_configure(void *data, struct xdg_surface *surface, uint32_t serial)
{
	xdg_surface_ack_configure(surface, serial);
	((struct window *)data)->configured = 1;
}

static const struct xdg_surface_listener surface_listener = { .configure = surface_configure };

static void toplevel_configure(void *data, struct xdg_toplevel *toplevel, int32_t width,
			       int32_t height, struct wl_array *states)
{
}

static void toplevel_close(void *data, struct xdg_toplevel *toplevel)
{
	((struct window *)data)->closed = 1;
}

static const struct xdg_toplevel_listener toplevel_listener = {
	.configure = toplevel_configure,
	.close = toplevel_close,
};

/* The scene in a window under the compositor, for `seconds`. */
static int window(int seconds, const char *path)
{
	struct wl_display *wl = wl_display_connect(NULL);
	if (!wl)
		return fail("wl_display_connect");
	struct window w = { 0 };
	struct wl_registry *registry = wl_display_get_registry(wl);
	wl_registry_add_listener(registry, &registry_listener, &w);
	wl_display_roundtrip(wl);
	if (!w.compositor || !w.wm)
		return fail("wl_compositor and xdg_wm_base");
	struct wl_surface *surface = wl_compositor_create_surface(w.compositor);
	struct xdg_surface *xdg = xdg_wm_base_get_xdg_surface(w.wm, surface);
	xdg_surface_add_listener(xdg, &surface_listener, &w);
	struct xdg_toplevel *toplevel = xdg_surface_get_toplevel(xdg);
	xdg_toplevel_add_listener(toplevel, &toplevel_listener, &w);
	xdg_toplevel_set_title(toplevel, NAME);
	wl_surface_commit(surface);
	while (!w.configured)
		if (wl_display_dispatch(wl) < 0)
			return fail("the first configure");

	PFNEGLGETPLATFORMDISPLAYEXTPROC get_display =
		(PFNEGLGETPLATFORMDISPLAYEXTPROC)eglGetProcAddress("eglGetPlatformDisplayEXT");
	if (!get_display)
		return fail("eglGetPlatformDisplayEXT");
	EGLDisplay display = get_display(EGL_PLATFORM_WAYLAND_KHR, wl, NULL);
	EGLint major, minor;
	if (display == EGL_NO_DISPLAY || !eglInitialize(display, &major, &minor))
		return fail("eglInitialize");
	if (!eglBindAPI(EGL_OPENGL_ES_API))
		return fail("eglBindAPI");
	/* No alpha: an opaque surface, which Mesa gives as XRGB8888. */
	const EGLint config_attributes[] = {
		EGL_SURFACE_TYPE, EGL_WINDOW_BIT,
		EGL_RENDERABLE_TYPE, RENDERABLE,
		EGL_RED_SIZE, 8, EGL_GREEN_SIZE, 8, EGL_BLUE_SIZE, 8, EGL_ALPHA_SIZE, 0,
		EGL_DEPTH_SIZE, 16,
		EGL_NONE,
	};
	/* The deepest colour sorts first (a 10-bit XRGB2101010 one): take the
	 * first of 8 bits exactly. */
	EGLConfig found[64], config = 0;
	EGLint configs = 0;
	if (!eglChooseConfig(display, config_attributes, found, 64, &configs))
		return fail("eglChooseConfig");
	for (EGLint i = 0; i < configs && !config; i++) {
		EGLint red = 0, alpha = 0;
		eglGetConfigAttrib(display, found[i], EGL_RED_SIZE, &red);
		eglGetConfigAttrib(display, found[i], EGL_ALPHA_SIZE, &alpha);
		if (red == 8 && alpha == 0)
			config = found[i];
	}
	if (!config)
		return fail("an XRGB8888 config");
	const EGLint context_attributes[] = { CONTEXT_VERSION, EGL_NONE };
	EGLContext context = eglCreateContext(display, config, EGL_NO_CONTEXT, context_attributes);
	if (context == EGL_NO_CONTEXT)
		return fail("eglCreateContext");
	struct wl_egl_window *native = wl_egl_window_create(surface, WIDTH, HEIGHT);
	if (!native)
		return fail("wl_egl_window_create");
	EGLSurface egl_surface =
		eglCreateWindowSurface(display, config, (EGLNativeWindowType)native, NULL);
	if (egl_surface == EGL_NO_SURFACE)
		return fail("eglCreateWindowSurface");
	if (!eglMakeCurrent(display, egl_surface, egl_surface, context))
		return fail("eglMakeCurrent");
	printf(NAME ": GL_RENDERER %s\n", (const char *)glGetString(GL_RENDERER));
	printf(NAME ": GL_VERSION %s\n", (const char *)glGetString(GL_VERSION));
	struct scene s;
	if (!scene_setup(&s))
		return fail("the scene");
	static uint8_t pixels[WIDTH * HEIGHT * 4];
	uint64_t started = now_us();
	uint64_t until = started + (uint64_t)seconds * 1000000u;
	int frames = 0;
	while (!w.closed && (frames == 0 || now_us() < until)) {
		scene_draw(&s);
		if (path && !read_back(pixels))
			return fail("glReadPixels");
		if (!eglSwapBuffers(display, egl_surface))
			return fail("eglSwapBuffers");
		frames++;
		if (wl_display_dispatch_pending(wl) < 0)
			return fail("wl_display_dispatch_pending");
	}
	uint64_t took = now_us() - started;
	printf(NAME ": %d frames in a window in %llu us\n", frames, (unsigned long long)took);
	if (path) {
		if (!write_ppm(path, pixels))
			return fail("the picture file");
		printf(NAME ": the last frame is %s\n", path);
	}
	eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
	eglDestroySurface(display, egl_surface);
	wl_egl_window_destroy(native);
	eglDestroyContext(display, context);
	eglTerminate(display);
	xdg_toplevel_destroy(toplevel);
	xdg_surface_destroy(xdg);
	wl_surface_destroy(surface);
	wl_display_disconnect(wl);
	printf(NAME ": done\n");
	return 0;
}
#endif

int main(int argc, char **argv)
{
	if (argc == 3 && strcmp(argv[1], "--reference") == 0)
		return reference(argv[2]);
#ifdef GZ11_WAYLAND
	if ((argc == 3 || argc == 4) && strcmp(argv[1], "--window") == 0)
		return window(atoi(argv[2]), argc == 4 ? argv[3] : NULL);
	fprintf(stderr, "usage: " NAME " --window <seconds> [file.ppm] | --reference <file.ppm>\n");
	return 2;
#else
	if (argc != 1) {
		fprintf(stderr, "usage: " NAME " [--reference <file.ppm>]\n");
		return 2;
	}
	return guest();
#endif
}
