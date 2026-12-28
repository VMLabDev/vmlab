/* metal.h (card #3630): Metal's public interface from plain C, through the Objective-C runtime, with no Apple header. So the
   programs build on Linux with zig, for macOS 13.0, and one file runs on every later version. The numbers of the constants are
   those of Apple's public Metal documentation. */
#include <dlfcn.h>
#include <math.h>
#include <signal.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>
typedef void *id;
typedef unsigned long ul;
typedef struct { ul w, h, d; } Size;
typedef struct { ul x, y, z, w, h, d; } Region;
typedef struct { double r, g, b, a; } Colour;
typedef struct { ul size, align; } SizeAlign;
static id (*objc_class)(const char *);
static id (*selector)(const char *);
static void *msg;
static id dev, queue;

/* One message: SEND(return type, object, "name:", types...)(values...) */
#define SEND(ret, obj, name, ...) ((ret(*)(id, id, ##__VA_ARGS__))msg)(obj, selector(name)
static id get(id o, const char *s) { return SEND(id, o, s)); }
static ul num(id o, const char *s) { return SEND(ul, o, s)); }
static bool yes(id o, const char *s) { return SEND(bool, o, s)); }
static void set(id o, const char *s, ul v) { SEND(void, o, s, ul), v); }
static void put(id o, const char *s, id v) { SEND(void, o, s, id), v); }
static id at(id o, ul i) { return SEND(id, o, "objectAtIndexedSubscript:", ul), i); }
static id with(id o, const char *s, id v) { return SEND(id, o, s, id), v); }
static bool has(id o, const char *s) { return SEND(bool, o, "respondsToSelector:", id), selector(s)); }
static id make(const char *c) { return get(get(objc_class(c), "alloc"), "init"); }
static id str(const char *s) { return SEND(id, objc_class("NSString"), "stringWithUTF8String:", const char *), s); }
static const char *text(id s) { return s ? SEND(const char *, s, "UTF8String")) : "none"; }
static id pool_open(void) { return make("NSAutoreleasePool"); }
static void pool_close(id p) { get(p, "drain"); }
static double now(void) { struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return t.tv_sec + t.tv_nsec / 1e9; }

/* An abort ends the process with this code, so that no crash report is written on the machine */
#define DIED 99
static void died(int s) { (void)s; _exit(DIED); }

static void metal_open(void) {
    int all[] = {SIGABRT, SIGSEGV, SIGBUS, SIGILL, SIGTRAP, SIGFPE, SIGSYS};
    for (unsigned i = 0; i < sizeof all / sizeof *all; i++) signal(all[i], died);
    /* CoreGraphics: a program without a window finds the default device only with it in the process (Apple's documentation) */
    const char *f[] = {"Foundation", "CoreGraphics", "IOSurface", "Metal"}; char path[200];
    for (int i = 0; i < 4; i++) { snprintf(path, sizeof path, "/System/Library/Frameworks/%s.framework/%s", f[i], f[i]); dlopen(path, RTLD_NOW); }
    objc_class = (id (*)(const char *))dlsym(RTLD_DEFAULT, "objc_getClass");
    selector = (id (*)(const char *))dlsym(RTLD_DEFAULT, "sel_registerName");
    msg = dlsym(RTLD_DEFAULT, "objc_msgSend");
    id (*device)(void) = (id (*)(void))dlsym(RTLD_DEFAULT, "MTLCreateSystemDefaultDevice");
    dev = device ? device() : 0;
    if (!dev) { fprintf(stderr, "no Metal device\n"); exit(1); }
    queue = get(dev, "newCommandQueue");
}
static id library(const char *source, long *code) {
    id error = 0, l = SEND(id, dev, "newLibraryWithSource:options:error:", id, id, id *), str(source), 0, &error);
    if (code) *code = l ? 0 : error ? (long)num(error, "code") : -1;
    if (!l) fprintf(stderr, "our shader does not compile: %s\n", error ? text(get(error, "localizedDescription")) : "no text");
    if (!l && !code) exit(1);
    return l;
}
static id function(id lib, const char *name) { return with(lib, "newFunctionWithName:", str(name)); }
static id kernel_state(id f, long *code) {
    id error = 0, p = f ? SEND(id, dev, "newComputePipelineStateWithFunction:error:", id, id *), f, &error) : 0;
    if (code) *code = p ? 0 : error ? (long)num(error, "code") : -1;
    return p;
}
static id draw_state(id d, long *code) {
    id error = 0, p = SEND(id, dev, "newRenderPipelineStateWithDescriptor:error:", id, id *), d, &error);
    if (code) *code = p ? 0 : error ? (long)num(error, "code") : -1;
    return p;
}
