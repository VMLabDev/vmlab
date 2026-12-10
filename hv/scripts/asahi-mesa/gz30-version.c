/*
 * The version program of asahi GZ30 (hv/docs/plans/phase-asahi/GS1-GPU.md,
 * GU19): which OpenGL and OpenGL ES versions the driver states, on EGL's
 * surfaceless platform with no surface (EGL_KHR_surfaceless_context). Run
 * with MESA_LOADER_DRIVER_OVERRIDE=zink it asks zink on the Vulkan driver,
 * without it Mesa's GL driver for the AGX.
 *
 * For each of OpenGL ES, OpenGL's core profile and OpenGL's compatibility
 * profile it creates the context of the highest version it asks for that
 * the driver gives, from a fixed list, makes it current and prints
 * GL_VERSION, GL_SHADING_LANGUAGE_VERSION and GL_RENDERER:
 *
 *   gz30-version: <api> <asked>: GL_VERSION <...>
 *
 * or that no version of the list gives a context. glGetString is taken
 * through eglGetProcAddress (EGL_KHR_get_all_proc_addresses): the program
 * links against EGL alone, so one binary asks both APIs. Written for this
 * repo (C1, D3); it copies nothing of Mesa.
 */
#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <stdio.h>

#ifndef EGL_PLATFORM_SURFACELESS_MESA
#define EGL_PLATFORM_SURFACELESS_MESA 0x31DD
#endif
#ifndef EGL_NO_CONFIG_KHR
#define EGL_NO_CONFIG_KHR ((EGLConfig)0)
#endif

#define GL_RENDERER 0x1F01
#define GL_VERSION 0x1F02
#define GL_SHADING_LANGUAGE_VERSION 0x8B8C

typedef const unsigned char *(*get_string_fn)(unsigned int);

struct version {
	int major, minor;
};

static const struct version es[] = { { 3, 2 }, { 3, 1 }, { 3, 0 }, { 2, 0 } };
static const struct version gl[] = {
	{ 4, 6 }, { 4, 5 }, { 4, 4 }, { 4, 3 }, { 4, 2 }, { 4, 1 }, { 4, 0 },
	{ 3, 3 }, { 3, 2 }, { 3, 1 }, { 3, 0 }, { 2, 1 },
};

static const char *text(get_string_fn get_string, unsigned int name)
{
	const unsigned char *s = get_string(name);
	return s ? (const char *)s : "(none)";
}

/* The highest version of the list that gives a context of api with the
 * profile (0 for none), printed. Returns 1 when one did. */
static int ask(EGLDisplay display, const char *label, EGLenum api, EGLint profile,
	       const struct version *list, int count)
{
	if (!eglBindAPI(api)) {
		printf("gz30-version: %s: eglBindAPI failed (EGL error 0x%x)\n", label,
		       eglGetError());
		return 0;
	}
	get_string_fn get_string = (get_string_fn)eglGetProcAddress("glGetString");
	for (int i = 0; i < count; i++) {
		EGLint attributes[7];
		int n = 0;
		attributes[n++] = EGL_CONTEXT_MAJOR_VERSION;
		attributes[n++] = list[i].major;
		attributes[n++] = EGL_CONTEXT_MINOR_VERSION;
		attributes[n++] = list[i].minor;
		if (profile) {
			attributes[n++] = EGL_CONTEXT_OPENGL_PROFILE_MASK;
			attributes[n++] = profile;
		}
		attributes[n] = EGL_NONE;
		EGLContext context =
			eglCreateContext(display, EGL_NO_CONFIG_KHR, EGL_NO_CONTEXT, attributes);
		if (context == EGL_NO_CONTEXT)
			continue;
		if (!eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, context)) {
			printf("gz30-version: %s %d.%d: eglMakeCurrent failed (EGL error 0x%x)\n",
			       label, list[i].major, list[i].minor, eglGetError());
			eglDestroyContext(display, context);
			return 0;
		}
		if (!get_string) {
			printf("gz30-version: %s: no glGetString\n", label);
		} else {
			printf("gz30-version: %s %d.%d: GL_VERSION %s\n", label, list[i].major,
			       list[i].minor, text(get_string, GL_VERSION));
			printf("gz30-version: %s %d.%d: GL_SHADING_LANGUAGE_VERSION %s\n", label,
			       list[i].major, list[i].minor,
			       text(get_string, GL_SHADING_LANGUAGE_VERSION));
			printf("gz30-version: %s %d.%d: GL_RENDERER %s\n", label, list[i].major,
			       list[i].minor, text(get_string, GL_RENDERER));
		}
		eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
		eglDestroyContext(display, context);
		return 1;
	}
	printf("gz30-version: %s: no version of the list gives a context (EGL error 0x%x)\n",
	       label, eglGetError());
	return 0;
}

int main(void)
{
	PFNEGLGETPLATFORMDISPLAYEXTPROC get_display =
		(PFNEGLGETPLATFORMDISPLAYEXTPROC)eglGetProcAddress("eglGetPlatformDisplayEXT");
	if (!get_display) {
		printf("gz30-version: no eglGetPlatformDisplayEXT\n");
		return 1;
	}
	EGLDisplay display = get_display(EGL_PLATFORM_SURFACELESS_MESA, EGL_DEFAULT_DISPLAY, NULL);
	EGLint major, minor;
	if (display == EGL_NO_DISPLAY || !eglInitialize(display, &major, &minor)) {
		printf("gz30-version: eglInitialize failed (EGL error 0x%x)\n", eglGetError());
		return 1;
	}
	printf("gz30-version: EGL_VERSION %s\n", eglQueryString(display, EGL_VERSION));
	printf("gz30-version: EGL_CLIENT_APIS %s\n", eglQueryString(display, EGL_CLIENT_APIS));
	int got = 0;
	got += ask(display, "OpenGL ES", EGL_OPENGL_ES_API, 0, es, sizeof(es) / sizeof(es[0]));
	got += ask(display, "OpenGL core", EGL_OPENGL_API, EGL_CONTEXT_OPENGL_CORE_PROFILE_BIT,
		   gl + 0, 9);
	got += ask(display, "OpenGL compatibility", EGL_OPENGL_API,
		   EGL_CONTEXT_OPENGL_COMPATIBILITY_PROFILE_BIT, gl, sizeof(gl) / sizeof(gl[0]));
	eglTerminate(display);
	printf("gz30-version: %d of 3 APIs give a context\n", got);
	printf("gz30-version: done\n");
	return 0;
}
