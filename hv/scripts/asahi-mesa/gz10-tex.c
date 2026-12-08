/*
 * The GL program of asahi GZ10d (hv/docs/plans/phase-asahi/GS1-GPU.md, row
 * GZ10, and GZ10-REPORT.md, S4): textures in a draw, read back. It makes an
 * RGBA8 buffer object of 128 by 64 pixels with GBM in the linear layout,
 * imports it into EGL as an image, attaches it to an FBO, and draws two
 * frames of nine quads each:
 *
 * - a mipmapped 64 by 64 RGBA8 texture whose level 0 is a pattern (each
 *   texel's red and green its column and row times 4) and whose other
 *   levels are each one colour, sampled at the implicit level with nearest
 *   filters: one quad at level 0, where each pixel is the texel under it,
 *   one at level 2 and one at level 4, the level chosen by the scale of the
 *   coordinate (gl_FragCoord times 1/64, 1/16 and 1/4);
 * - a cube map of 16 by 16 whose six faces are each one colour, sampled in
 *   six quads, each in the direction of one face.
 *
 * Between the two frames it changes a square of level 0 and one face of the
 * cube with glTexSubImage2D, and the second frame must show the change
 * (GR5) and keep the rest. It reads every pixel back with glReadPixels and
 * checks points away from the edges of the quads (GX5).
 *
 * The coordinates of those two frames come from gl_FragCoord. A third frame
 * (GZ9c) draws a textured cube mesh, its texture coordinates in a varying:
 * a cube rotated about two axes, its 24 vertices and 36 indices drawn with
 * glDrawElements, back faces culled, each face the whole of a 16 by 16
 * texture of 4 by 4 blocks of one colour, nearest filters. Each pixel at
 * least a pixel from a face's edges and away from a block's edges is
 * checked against the block its texture coordinates fall in, computed here
 * from the same projection. Lossless compression is turned off
 * (ASAHI_MESA_DEBUG=nocompress): Mesa uploads into a compressed texture by
 * a compute blit that writes an image, which GZ16 runs.
 *
 * Mesa makes each frame a render job; the textures are there only if the
 * GPU model decoded their descriptors, converted their GPU-tiled layout to
 * the host's and bound them with their samplers (GZ10d), and the change only
 * if it saw the guest's write into the texture's pages (GZ10b). Written for
 * this repo (C1, D3); it copies nothing of Mesa.
 */
#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES2/gl2.h>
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
#define TEX 64
#define LEVELS 7
#define CUBE 16

static int fail(const char *what)
{
	printf("gz10-tex: %s failed (EGL error 0x%x, GL error 0x%x)\n", what,
	       eglGetError(), glGetError());
	return 1;
}

static const char *vs_source =
	"attribute vec2 pos;\n"
	"void main() { gl_Position = vec4(pos, 0.0, 1.0); }\n";
static const char *fs_tex_source =
	"precision highp float;\n"
	"uniform sampler2D tex;\n"
	"uniform vec2 scale;\n"
	"void main() { gl_FragColor = texture2D(tex, gl_FragCoord.xy * scale); }\n";
static const char *fs_cube_source =
	"precision highp float;\n"
	"uniform samplerCube cube;\n"
	"uniform vec3 axis;\n"
	"void main() {\n"
	"  vec2 d = fract(gl_FragCoord.xy / 8.0) - 0.5;\n"
	"  gl_FragColor = textureCube(cube, axis + 0.2 * vec3(d, d.x));\n"
	"}\n";

/* The colour of level n > 0 of the mipmapped texture, and of face f of the
 * cube. */
static void level_colour(int n, uint8_t out[4])
{
	out[0] = (uint8_t)(n * 36);
	out[1] = (uint8_t)(255 - n * 36);
	out[2] = (uint8_t)((n * 90) & 255);
	out[3] = 255;
}

static void face_colour(int f, uint8_t out[4])
{
	static const uint8_t faces[6][4] = {
		{ 230, 20, 20, 255 }, { 20, 230, 20, 255 }, { 20, 20, 230, 255 },
		{ 230, 230, 20, 255 }, { 20, 230, 230, 255 }, { 230, 20, 230, 255 },
	};
	memcpy(out, faces[f], 4);
}

/* The level 0 texel (x, y) of the mipmapped texture. */
static void pattern(int x, int y, uint8_t out[4])
{
	out[0] = (uint8_t)(x * 4);
	out[1] = (uint8_t)(y * 4);
	out[2] = 128;
	out[3] = 255;
}

static const uint8_t changed[4] = { 255, 0, 255, 255 };
static const uint8_t changed_face[4] = { 250, 128, 0, 255 };
/* The square of level 0 the second frame changes, and the cube face. */
#define SQ_X 16
#define SQ_Y 16
#define SQ 16
#define FACE_CHANGED 4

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
		printf("gz10-tex: the shader does not compile: %s\n", log);
		return 0;
	}
	return s;
}

static GLuint program_of(const char *vs_text, const char *fs_source)
{
	GLuint vs = shader(GL_VERTEX_SHADER, vs_text);
	GLuint fs = shader(GL_FRAGMENT_SHADER, fs_source);
	if (!vs || !fs)
		return 0;
	GLuint p = glCreateProgram();
	glAttachShader(p, vs);
	glAttachShader(p, fs);
	glBindAttribLocation(p, 0, "pos");
	glBindAttribLocation(p, 1, "uv");
	glLinkProgram(p);
	GLint ok = 0;
	glGetProgramiv(p, GL_LINK_STATUS, &ok);
	if (!ok) {
		printf("gz10-tex: the program does not link\n");
		return 0;
	}
	return p;
}

static GLuint program(const char *fs_source)
{
	return program_of(vs_source, fs_source);
}

/* A quad of pixels [x0, x1) by [y0, y1), rows from the bottom, as two
 * triangles in clip space. */
static void quad(GLfloat *v, int x0, int y0, int x1, int y1)
{
	GLfloat a = 2.0f * x0 / WIDTH - 1.0f, b = 2.0f * y0 / HEIGHT - 1.0f;
	GLfloat c = 2.0f * x1 / WIDTH - 1.0f, d = 2.0f * y1 / HEIGHT - 1.0f;
	const GLfloat q[12] = { a, b, c, b, c, d, a, b, c, d, a, d };
	memcpy(v, q, sizeof(q));
}

/* The quads: three of the mipmapped texture, then six of the cube. */
struct rect {
	int x0, y0, x1, y1;
};
static const struct rect rects[9] = {
	{ 0, 0, 64, 64 }, { 64, 0, 96, 32 }, { 96, 0, 128, 32 },
	{ 64, 32, 74, 64 }, { 74, 32, 84, 64 }, { 84, 32, 95, 64 },
	{ 95, 32, 106, 64 }, { 106, 32, 117, 64 }, { 117, 32, 128, 64 },
};
static const GLfloat scales[3] = { 1.0f / 64, 1.0f / 16, 1.0f / 4 };
static const GLfloat axes[6][3] = {
	{ 1, 0, 0 }, { -1, 0, 0 }, { 0, 1, 0 }, { 0, -1, 0 }, { 0, 0, 1 }, { 0, 0, -1 },
};

static GLuint prog_tex, prog_cube, tex, cube;

/* GZ9c: the textured cube mesh. */
static const char *vs_mesh_source =
	"attribute vec3 pos;\n"
	"attribute vec2 uv;\n"
	"varying vec2 v_uv;\n"
	"void main() { v_uv = uv; gl_Position = vec4(pos, 1.0); }\n";
static const char *fs_mesh_source =
	"precision highp float;\n"
	"uniform sampler2D tex;\n"
	"varying vec2 v_uv;\n"
	"void main() { gl_FragColor = texture2D(tex, v_uv); }\n";
#define BLOCKS 4
#define MESH_TEX 16

/* The colour of block (i, j) of the mesh's texture. */
static void block_colour(int i, int j, uint8_t out[4])
{
	out[0] = (uint8_t)(30 + 60 * i);
	out[1] = (uint8_t)(30 + 60 * j);
	out[2] = (uint8_t)(220 - 25 * (i + j));
	out[3] = 255;
}

/* A mesh vertex: clip-space x, y, z and its texture coordinates. */
struct mesh_vertex {
	float x, y, z, u, v;
};

static struct mesh_vertex mesh[24];
static GLushort mesh_indices[36];
static GLuint prog_mesh, mesh_tex;

/* The cube of side 1 rotated by 35 degrees about y and 25 about x, its
 * x over the frame's aspect, z halved: four corners a face, each face's
 * corners in turn around its outward normal, (0, 0), (1, 0), (1, 1) and
 * (0, 1) of the texture. */
static void make_mesh(void)
{
	static const int faces[6][4][3] = {
		{ { 1, -1, -1 }, { 1, 1, -1 }, { 1, 1, 1 }, { 1, -1, 1 } },
		{ { -1, -1, 1 }, { -1, 1, 1 }, { -1, 1, -1 }, { -1, -1, -1 } },
		{ { -1, 1, -1 }, { -1, 1, 1 }, { 1, 1, 1 }, { 1, 1, -1 } },
		{ { -1, -1, 1 }, { -1, -1, -1 }, { 1, -1, -1 }, { 1, -1, 1 } },
		{ { -1, -1, 1 }, { 1, -1, 1 }, { 1, 1, 1 }, { -1, 1, 1 } },
		{ { 1, -1, -1 }, { -1, -1, -1 }, { -1, 1, -1 }, { 1, 1, -1 } },
	};
	static const float uv[4][2] = { { 0, 0 }, { 1, 0 }, { 1, 1 }, { 0, 1 } };
	const float b = 35.0f * 3.14159265f / 180.0f, a = 25.0f * 3.14159265f / 180.0f;
	for (int f = 0; f < 6; f++) {
		for (int k = 0; k < 4; k++) {
			float x = 0.5f * faces[f][k][0], y = 0.5f * faces[f][k][1], z = 0.5f * faces[f][k][2];
			float x1 = cosf(b) * x + sinf(b) * z, z1 = -sinf(b) * x + cosf(b) * z;
			float y2 = cosf(a) * y - sinf(a) * z1, z2 = sinf(a) * y + cosf(a) * z1;
			struct mesh_vertex *m = &mesh[4 * f + k];
			m->x = x1 * (float)HEIGHT / WIDTH;
			m->y = y2;
			m->z = 0.5f * z2;
			m->u = uv[k][0];
			m->v = uv[k][1];
		}
		static const int tri[6] = { 0, 1, 2, 0, 2, 3 };
		for (int i = 0; i < 6; i++)
			mesh_indices[6 * f + i] = (GLushort)(4 * f + tri[i]);
	}
}

static int mesh_texture(void)
{
	static uint8_t texels[MESH_TEX * MESH_TEX * 4];
	for (int y = 0; y < MESH_TEX; y++)
		for (int x = 0; x < MESH_TEX; x++)
			block_colour(x * BLOCKS / MESH_TEX, y * BLOCKS / MESH_TEX,
				     &texels[(y * MESH_TEX + x) * 4]);
	glGenTextures(1, &mesh_tex);
	glBindTexture(GL_TEXTURE_2D, mesh_tex);
	glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
	glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
	glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
	glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
	glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA, MESH_TEX, MESH_TEX, 0, GL_RGBA,
		     GL_UNSIGNED_BYTE, texels);
	return glGetError() == GL_NO_ERROR;
}

static void draw_mesh(void)
{
	glClearColor(0.0f, 0.0f, 0.0f, 1.0f);
	glClear(GL_COLOR_BUFFER_BIT);
	glEnable(GL_CULL_FACE);
	glCullFace(GL_BACK);
	glFrontFace(GL_CCW);
	glUseProgram(prog_mesh);
	glActiveTexture(GL_TEXTURE0);
	glBindTexture(GL_TEXTURE_2D, mesh_tex);
	glUniform1i(glGetUniformLocation(prog_mesh, "tex"), 0);
	GLuint buffers[2];
	glGenBuffers(2, buffers);
	glBindBuffer(GL_ARRAY_BUFFER, buffers[0]);
	glBufferData(GL_ARRAY_BUFFER, sizeof(mesh), mesh, GL_STATIC_DRAW);
	glBindBuffer(GL_ELEMENT_ARRAY_BUFFER, buffers[1]);
	glBufferData(GL_ELEMENT_ARRAY_BUFFER, sizeof(mesh_indices), mesh_indices, GL_STATIC_DRAW);
	glVertexAttribPointer(0, 3, GL_FLOAT, GL_FALSE, sizeof(mesh[0]), (void *)0);
	glVertexAttribPointer(1, 2, GL_FLOAT, GL_FALSE, sizeof(mesh[0]),
			      (void *)(3 * sizeof(float)));
	glEnableVertexAttribArray(0);
	glEnableVertexAttribArray(1);
	glDrawElements(GL_TRIANGLES, 36, GL_UNSIGNED_SHORT, 0);
	glDisable(GL_CULL_FACE);
}

/* The colour of pixel (px, py) of the mesh frame, or 0 when it is too near
 * an edge of a face or of a block to say (GX5). */
static int mesh_expected(int px, int py, uint8_t want[4])
{
	double cx = px + 0.5, cy = py + 0.5;
	memset(want, 0, 4);
	want[3] = 255;
	for (int f = 0; f < 6; f++) {
		double x[4], y[4];
		for (int k = 0; k < 4; k++) {
			x[k] = (mesh[4 * f + k].x + 1.0) / 2.0 * WIDTH;
			y[k] = (mesh[4 * f + k].y + 1.0) / 2.0 * HEIGHT;
		}
		/* The parallelogram P0 + s (P1 - P0) + t (P3 - P0). */
		double e1x = x[1] - x[0], e1y = y[1] - y[0];
		double e3x = x[3] - x[0], e3y = y[3] - y[0];
		double area = e1x * e3y - e1y * e3x;
		if (fabs(area) < 1.0)
			continue;
		double dx = cx - x[0], dy = cy - y[0];
		double s = (dx * e3y - dy * e3x) / area;
		double t = (e1x * dy - e1y * dx) / area;
		double ds = fabs(area) / hypot(e3x, e3y), dt = fabs(area) / hypot(e1x, e1y);
		int inside = s > 0 && s < 1 && t > 0 && t < 1;
		int near_edge = fabs(s * ds) < 1.0 || fabs((1 - s) * ds) < 1.0 ||
				fabs(t * dt) < 1.0 || fabs((1 - t) * dt) < 1.0;
		if (near_edge && (area > 0 || inside))
			return 0;
		/* A back face (clockwise on the screen) is culled. */
		if (!inside || area < 0)
			continue;
		double bs = s * BLOCKS, bt = t * BLOCKS;
		int i = (int)bs, j = (int)bt;
		if ((bs - i) * ds / BLOCKS < 1.0 || (i + 1 - bs) * ds / BLOCKS < 1.0 ||
		    (bt - j) * dt / BLOCKS < 1.0 || (j + 1 - bt) * dt / BLOCKS < 1.0)
			return 0;
		block_colour(i, j, want);
	}
	return 1;
}

static int check_mesh(const uint8_t *pixels, int *count)
{
	int wrong = 0;
	for (int y = 0; y < HEIGHT; y++)
		for (int x = 0; x < WIDTH; x++) {
			uint8_t want[4];
			if (!mesh_expected(x, y, want))
				continue;
			(*count)++;
			const uint8_t *p = &pixels[(y * WIDTH + x) * 4];
			int same = 1;
			for (int c = 0; c < 4; c++)
				same &= abs((int)p[c] - (int)want[c]) <= 1;
			if (!same && wrong++ < 4)
				printf("gz10-tex: frame 3: (%d, %d) of the cube mesh is %u %u %u %u, not %u %u %u %u\n",
				       x, y, p[0], p[1], p[2], p[3], want[0], want[1], want[2], want[3]);
		}
	return wrong;
}

static int textures(void)
{
	static uint8_t texels[TEX * TEX * 4];
	glGenTextures(1, &tex);
	glBindTexture(GL_TEXTURE_2D, tex);
	/* The mipmap filter before the first level: Mesa's state tracker then
	 * allocates every level at once. Set after it, level 0 is allocated
	 * alone and copied into the full texture by a compute kernel when the
	 * texture is first drawn, which the model does not run yet. */
	glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST_MIPMAP_NEAREST);
	for (int n = 0, size = TEX; n < LEVELS; n++, size /= 2) {
		for (int y = 0; y < size; y++)
			for (int x = 0; x < size; x++) {
				uint8_t *t = &texels[(y * size + x) * 4];
				if (n == 0)
					pattern(x, y, t);
				else
					level_colour(n, t);
			}
		glTexImage2D(GL_TEXTURE_2D, n, GL_RGBA, size, size, 0, GL_RGBA,
			     GL_UNSIGNED_BYTE, texels);
	}
	glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
	glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_REPEAT);
	glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_REPEAT);

	glGenTextures(1, &cube);
	glBindTexture(GL_TEXTURE_CUBE_MAP, cube);
	glTexParameteri(GL_TEXTURE_CUBE_MAP, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
	for (int f = 0; f < 6; f++) {
		uint8_t c[4];
		face_colour(f, c);
		for (int i = 0; i < CUBE * CUBE; i++)
			memcpy(&texels[i * 4], c, 4);
		glTexImage2D(GL_TEXTURE_CUBE_MAP_POSITIVE_X + f, 0, GL_RGBA, CUBE, CUBE, 0,
			     GL_RGBA, GL_UNSIGNED_BYTE, texels);
	}
	glTexParameteri(GL_TEXTURE_CUBE_MAP, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
	glTexParameteri(GL_TEXTURE_CUBE_MAP, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
	glTexParameteri(GL_TEXTURE_CUBE_MAP, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
	return glGetError() == GL_NO_ERROR;
}

/* The second frame's change: a square of level 0 and one face. */
static int change(void)
{
	static uint8_t texels[CUBE * CUBE * 4];
	for (int i = 0; i < SQ * SQ; i++)
		memcpy(&texels[i * 4], changed, 4);
	glBindTexture(GL_TEXTURE_2D, tex);
	glTexSubImage2D(GL_TEXTURE_2D, 0, SQ_X, SQ_Y, SQ, SQ, GL_RGBA, GL_UNSIGNED_BYTE,
			texels);
	for (int i = 0; i < CUBE * CUBE; i++)
		memcpy(&texels[i * 4], changed_face, 4);
	glBindTexture(GL_TEXTURE_CUBE_MAP, cube);
	glTexSubImage2D(GL_TEXTURE_CUBE_MAP_POSITIVE_X + FACE_CHANGED, 0, 0, 0, CUBE, CUBE,
			GL_RGBA, GL_UNSIGNED_BYTE, texels);
	return glGetError() == GL_NO_ERROR;
}

static void draw_frame(void)
{
	glClearColor(0.0f, 0.0f, 0.0f, 1.0f);
	glClear(GL_COLOR_BUFFER_BIT);
	glUseProgram(prog_tex);
	glActiveTexture(GL_TEXTURE0);
	glBindTexture(GL_TEXTURE_2D, tex);
	glUniform1i(glGetUniformLocation(prog_tex, "tex"), 0);
	for (int i = 0; i < 3; i++) {
		glUniform2f(glGetUniformLocation(prog_tex, "scale"), scales[i], scales[i]);
		glDrawArrays(GL_TRIANGLES, 6 * i, 6);
	}
	glUseProgram(prog_cube);
	glActiveTexture(GL_TEXTURE1);
	glBindTexture(GL_TEXTURE_CUBE_MAP, cube);
	glUniform1i(glGetUniformLocation(prog_cube, "cube"), 1);
	for (int f = 0; f < 6; f++) {
		glUniform3fv(glGetUniformLocation(prog_cube, "axis"), 1, axes[f]);
		glDrawArrays(GL_TRIANGLES, 6 * (3 + f), 6);
	}
}

/* Check a pixel against the colour it must be. */
static int check(const uint8_t *pixels, int frame, int x, int y, const uint8_t want[4],
		 const char *what)
{
	const uint8_t *p = &pixels[(y * WIDTH + x) * 4];
	for (int c = 0; c < 4; c++)
		if (abs((int)p[c] - (int)want[c]) > 1) {
			printf("gz10-tex: frame %d: (%d, %d) %s is %u %u %u %u, not %u %u %u %u\n",
			       frame, x, y, what, p[0], p[1], p[2], p[3], want[0], want[1],
			       want[2], want[3]);
			return 1;
		}
	return 0;
}

/* The points of a frame; the second frame expects the change. */
static int check_frame(const uint8_t *pixels, int frame, int *count)
{
	int wrong = 0;
	uint8_t want[4];
	/* Level 0: each pixel the texel under it, the changed square too. */
	static const int at[][2] = {
		{ 2, 3 }, { 10, 50 }, { 33, 7 }, { 60, 61 }, { 47, 20 },
		{ 20, 20 }, { 30, 17 }, { 17, 30 }, { 8, 40 }, { 40, 40 },
	};
	for (unsigned i = 0; i < sizeof(at) / sizeof(at[0]); i++) {
		int x = at[i][0], y = at[i][1];
		int in = x >= SQ_X && x < SQ_X + SQ && y >= SQ_Y && y < SQ_Y + SQ;
		if (frame == 2 && in)
			memcpy(want, changed, 4);
		else
			pattern(x, y, want);
		wrong += check(pixels, frame, x, y, want,
			       frame == 2 && in ? "level 0, changed" : "level 0");
		(*count)++;
	}
	/* Levels 2 and 4. */
	static const int lv[][3] = {
		{ 70, 5, 2 }, { 90, 26, 2 }, { 80, 16, 2 }, { 100, 5, 4 }, { 124, 26, 4 }, { 112, 16, 4 },
	};
	for (unsigned i = 0; i < sizeof(lv) / sizeof(lv[0]); i++) {
		level_colour(lv[i][2], want);
		wrong += check(pixels, frame, lv[i][0], lv[i][1], want,
			       lv[i][2] == 2 ? "level 2" : "level 4");
		(*count)++;
	}
	/* The cube's faces. */
	for (int f = 0; f < 6; f++) {
		const struct rect *r = &rects[3 + f];
		if (frame == 2 && f == FACE_CHANGED)
			memcpy(want, changed_face, 4);
		else
			face_colour(f, want);
		for (int y = 38; y < 64; y += 10) {
			wrong += check(pixels, frame, (r->x0 + r->x1) / 2, y, want, "cube face");
			(*count)++;
		}
	}
	return wrong;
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
	GLuint target, framebuffer;
	glGenTextures(1, &target);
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
	for (int frame = 1; frame <= 2; frame++) {
		if (frame == 2 && !change()) {
			fail("the change of the textures");
			wrong = -1;
			goto out;
		}
		draw_frame();
		memset(pixels, 0x5a, sizeof(pixels));
		glReadPixels(0, 0, WIDTH, HEIGHT, GL_RGBA, GL_UNSIGNED_BYTE, pixels);
		if (glGetError() != GL_NO_ERROR) {
			fail("glReadPixels");
			wrong = -1;
			goto out;
		}
		int count = 0;
		int bad = check_frame(pixels, frame, &count);
		printf("gz10-tex: frame %d: %d of %d points are wrong\n", frame, bad, count);
		wrong += bad;
	}
	/* GZ9c: the textured cube mesh. */
	draw_mesh();
	memset(pixels, 0x5a, sizeof(pixels));
	glReadPixels(0, 0, WIDTH, HEIGHT, GL_RGBA, GL_UNSIGNED_BYTE, pixels);
	if (glGetError() != GL_NO_ERROR) {
		fail("glReadPixels of the cube mesh");
		wrong = -1;
		goto out;
	}
	{
		int count = 0;
		int bad = check_mesh(pixels, &count);
		printf("gz10-tex: frame 3: %d of %d points of the cube mesh are wrong\n", bad, count);
		if (count < 400) {
			printf("gz10-tex: frame 3: too few points of the cube mesh to check\n");
			bad++;
		}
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
	const EGLint attributes[] = { EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE };
	EGLContext context = eglCreateContext(display, EGL_NO_CONFIG_KHR, EGL_NO_CONTEXT, attributes);
	if (context == EGL_NO_CONTEXT)
		return fail("eglCreateContext");
	if (!eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, context))
		return fail("eglMakeCurrent");
	printf("gz10-tex: GL_RENDERER %s\n", (const char *)glGetString(GL_RENDERER));

	prog_tex = program(fs_tex_source);
	prog_cube = program(fs_cube_source);
	prog_mesh = program_of(vs_mesh_source, fs_mesh_source);
	if (!prog_tex || !prog_cube || !prog_mesh)
		return fail("the programs");
	make_mesh();
	static GLfloat vertices[9 * 12];
	for (int i = 0; i < 9; i++)
		quad(&vertices[12 * i], rects[i].x0, rects[i].y0, rects[i].x1, rects[i].y1);
	GLuint vbo;
	glGenBuffers(1, &vbo);
	glBindBuffer(GL_ARRAY_BUFFER, vbo);
	glBufferData(GL_ARRAY_BUFFER, sizeof(vertices), vertices, GL_STATIC_DRAW);
	glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, 0);
	glEnableVertexAttribArray(0);
	if (!textures() || !mesh_texture())
		return fail("the textures");

	long wrong = frames(display, gbm);
	if (wrong == 0)
		printf("gz10-tex: the textures are drawn, their levels and faces, the change shows, and the cube mesh is textured\n");

	eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
	eglDestroyContext(display, context);
	eglTerminate(display);
	gbm_device_destroy(gbm);
	close(node);
	printf("gz10-tex: done\n");
	return wrong == 0 ? 0 : 1;
}
