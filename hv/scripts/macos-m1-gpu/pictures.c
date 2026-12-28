/* pictures.c (card #3630): small pictures of our own, drawn offscreen by Metal, the same on a real M1 Mac and in the emulated one.
     pictures list
     pictures draw OUT [PART...]          OUT gets NAME.raw a scene (rows from the top, no padding) and index.jsonl, a line each
     pictures time RUNS [PART...]         a line each: name, first time, then the median, least and most of RUNS, by the program and by the GPU
   PART is the start of the name of a scene. A scene that ends the process or that the GPU fails is told in the index, and a new
   process goes on behind it: macOS gives no more GPU work to a process after a few failed commands. */
#include "metal.h"
#include <spawn.h>
#include <sys/stat.h>
#include <sys/wait.h>
static const char *SHADERS =
#include "shaders.inc"
;
extern char **environ;
enum { A8 = 1, R8 = 10, R8S = 11, R16 = 20, R16F = 25, RG8 = 30, B5G6R5 = 40, BGR5A1 = 43, R32F = 55, RG16 = 60, RG16F = 65, RGBA8 = 70, RGBA8S = 71, BGRA8 = 80, BGRA8S = 81, RGB10A2 = 90, RG11B10F = 92, RGB9E5 = 93,
    BGR10A2 = 94, RGBA16 = 110, RGBA16F = 115, RGBA32U = 123, RGBA32F = 125, BC1 = 130, BC3 = 134, BC7 = 152, ETC2 = 180, ASTC4 = 204, ASTC8 = 212, XR64 = 552, XR32 = 554 };
static const struct { int f; const char *name; int bytes; } FORMAT[] = {{A8, "a8", 1}, {R8, "r8", 1}, {R8S, "r8s", 1}, {R16, "r16", 2}, {R16F, "r16f", 2}, {RG8, "rg8", 2}, {B5G6R5, "b5g6r5", 2}, {BGR5A1, "bgr5a1", 2}, {R32F, "r32f", 4}, {RG16, "rg16", 4},
    {RG16F, "rg16f", 4}, {RGBA8, "rgba8", 4}, {RGBA8S, "rgba8s", 4}, {BGRA8, "bgra8", 4}, {BGRA8S, "bgra8s", 4}, {RGB10A2, "rgb10a2", 4}, {RG11B10F, "rg11b10f", 4}, {RGB9E5, "rgb9e5", 4}, {BGR10A2, "bgr10a2", 4}, {RGBA16, "rgba16", 8},
    {RGBA16F, "rgba16f", 8}, {RGBA32U, "rgba32u", 16}, {RGBA32F, "rgba32f", 16}, {XR64, "bgra10xr", 8}, {XR32, "bgr10xr", 4}, {BC1, "bc1", 8}, {BC3, "bc3", 16}, {BC7, "bc7", 16}, {ETC2, "etc2", 8}, {ASTC4, "astc4", 16}, {ASTC8, "astc8", 16}};
#define N(a) (int)(sizeof(a) / sizeof *(a))
typedef struct { ul x, y, w, h; } Region4;
static int entry(int f) { for (int i = 0; i < N(FORMAT); i++) if (FORMAT[i].f == f) return i; exit(1); }
static const char *fname(int f) { return FORMAT[entry(f)].name; }
static int bytes(int f) { return FORMAT[entry(f)].bytes; }

/* What a scene makes once and uses in each run: textures and buffers by a number, pipelines by their names. Pipelines stay for the
   next scenes when pictures are drawn, as each one takes the guest a second. When times are taken each scene builds its own */
static id lib, textures[96], buffers[16];
static struct { char key[120]; id p; } pipes[1000];
static int npipes;
static id saved(const char *k) { for (int i = 0; i < npipes; i++) if (!strcmp(pipes[i].key, k)) return pipes[i].p; return 0; }
static id save(const char *k, id p) { if (!p) { fprintf(stderr, "no pipeline %s\n", k); _exit(97); } snprintf(pipes[npipes].key, 120, "%s", k); return pipes[npipes++].p = p; }
enum { SHARED = 0, PRIVATE = 2, MEMORYLESS = 3 };
typedef struct { int f, w, h, levels, storage, type, depth, samples; } Tex;
static id texture(int slot, Tex x) {
    if (textures[slot]) return textures[slot];
    id d = make("MTLTextureDescriptor"); int type = x.type ? x.type : x.samples > 1 ? 4 : 2;
    set(d, "setTextureType:", type); set(d, "setPixelFormat:", x.f); set(d, "setWidth:", x.w); set(d, "setHeight:", x.h); set(d, "setMipmapLevelCount:", x.levels ? x.levels : 1);
    if (x.depth) set(d, type == 7 ? "setDepth:" : "setArrayLength:", x.depth);
    if (x.samples) set(d, "setSampleCount:", x.samples);
    bool packed = (x.f >= 130 && x.f < 250) || x.f == RGB9E5, writes = x.f != BGRA8S && x.f != RGBA8S && x.f != R8S && x.f != B5G6R5 && x.f != BGR5A1 && x.f != A8;
    set(d, "setUsage:", x.storage == MEMORYLESS ? 4 : packed ? 1 : x.samples > 1 ? 5 : writes ? 23 : 21); set(d, "setStorageMode:", x.storage);
    id t = with(dev, "newTextureWithDescriptor:", d); if (!t) { fprintf(stderr, "no texture\n"); _exit(97); } return textures[slot] = t;
}
static id level(int slot, id t, int f, int l) { return textures[slot] ? textures[slot] : (textures[slot] = SEND(id, t, "newTextureViewWithPixelFormat:textureType:levels:slices:", ul, ul, ul, ul, ul, ul), f, 2, l, 1, 0, 1)); }
static id buffer(int slot, const void *data, ul n) {
    if (buffers[slot]) return buffers[slot];
    buffers[slot] = SEND(id, dev, "newBufferWithLength:options:", ul, ul), n, 0); if (data) memcpy(SEND(void *, buffers[slot], "contents")), data, n); return buffers[slot];
}
static uint32_t seed; static uint32_t rnd(void) { seed ^= seed << 13; seed ^= seed >> 17; return seed ^= seed << 5; }
static void upload(id t, int l, int layer, int f, int w, int h, const void *data) {
    int block = f == ASTC8 ? 8 : f >= 130 && f < 250 ? 4 : 1; ul row = (ul)((w + block - 1) / block) * bytes(f);
    SEND(void, t, "replaceRegion:mipmapLevel:slice:withBytes:bytesPerRow:bytesPerImage:", Region, ul, ul, const void *, ul, ul), (Region){0, 0, 0, w, h, 1}, l, layer, data, row, 0);
}
/* A texture of random bytes of our own, the same each time. Floats stay finite: their upper exponent bit is off */
static id noise(int slot, int f, int w, int h) {
    if (textures[slot]) return textures[slot];
    id t = texture(slot, (Tex){f, w, h, 1, SHARED, 0, 0, 0}); int block = f == ASTC8 ? 8 : f >= 130 && f < 250 ? 4 : 1; ul n = (ul)((w + block - 1) / block) * ((h + block - 1) / block) * bytes(f);
    uint32_t *d = calloc(1, n + 4); seed = 3630; for (ul i = 0; i < n / 4 + 1; i++) d[i] = f == RGBA16F || f == RG16F || f == R16F ? rnd() & 0x3fff3fff : f == R32F || f == RGBA32F ? (rnd() & 0x007fffff) | 0x3f000000 : f == XR64 ? rnd() & 0xffc0ffc0 : f == RG11B10F ? rnd() & 0x7fdffbff : f == RGB9E5 ? (rnd() & 0x07ffffff) | 0x80000000 : rnd();
    if (f == ASTC4 || f == ASTC8) for (ul i = 0; i < n / 16; i++) { uint8_t *b = (uint8_t *)d + i * 16; b[0] = 0xfc; b[1] = 0xfd; b[2] = b[3] = b[4] = b[5] = b[6] = b[7] = 0xff; } /* one colour a block, by the public format */
    upload(t, 0, 0, f, w, h, d); free(d); return t;
}

/* Encoding */
static id cb, enc, stencil; static int fmts[4], nfmts, msaa; static float target[2];
typedef struct { id t; int f, load, store, l; id resolve; } Target; /* load: 0 no matter, 1 load, 2 clear. store: 1 yes */
static void begin(int n, Target *a, int w, int h) {
    id d = get(objc_class("MTLRenderPassDescriptor"), "renderPassDescriptor");
    for (int i = 0; i < n; i++) {
        id c = at(get(d, "colorAttachments"), i); put(c, "setTexture:", a[i].t); set(c, "setLoadAction:", a[i].load); set(c, "setStoreAction:", a[i].resolve ? 2 : a[i].store); set(c, "setLevel:", a[i].l);
        if (a[i].resolve) put(c, "setResolveTexture:", a[i].resolve);
        SEND(void, c, "setClearColor:", Colour), i ? (Colour){0, 0, 0, 0} : (Colour){.25, .5, .75, 1}); fmts[i] = a[i].f;
    }
    if (stencil) { id c = get(d, "stencilAttachment"); put(c, "setTexture:", stencil); set(c, "setLoadAction:", 2); set(c, "setStoreAction:", 0); }
    nfmts = n; target[0] = w; target[1] = h; msaa = 1; enc = with(cb, "renderCommandEncoderWithDescriptor:", d); SEND(void, enc, "setVertexBytes:length:atIndex:", const void *, ul, ul), target, 8, 0);
}
static void pass(id t, int f, int load, int w, int h) { begin(1, &(Target){t, f, load, 1, 0, 0}, w, h); }
static void end(void) { get(enc, "endEncoding"); }
enum { NONE, OVER, ADD, MULTIPLY, SCREEN };
static void state(const char *v, const char *f, int blend) {
    static const int B[][4] = {{0}, {1, 5, 1, 5}, {1, 1, 1, 1}, {6, 0, 8, 0}, {1, 3, 1, 5}}; char k[120]; int n = snprintf(k, 120, "%s %s %d %d %d", v, f, blend, msaa, !!stencil); for (int i = 0; i < nfmts; i++) n += snprintf(k + n, 120 - n, " %d", fmts[i]);
    id p = saved(k);
    if (!p) {
        id d = make("MTLRenderPipelineDescriptor"); put(d, "setVertexFunction:", function(lib, v)); put(d, "setFragmentFunction:", function(lib, f)); set(d, "setRasterSampleCount:", msaa);
        if (stencil) set(d, "setStencilAttachmentPixelFormat:", 253);
        for (int i = 0; i < nfmts; i++) {
            id a = at(get(d, "colorAttachments"), i); set(a, "setPixelFormat:", fmts[i]);
            if (blend) { set(a, "setBlendingEnabled:", 1); set(a, "setSourceRGBBlendFactor:", B[blend][0]); set(a, "setDestinationRGBBlendFactor:", B[blend][1]); set(a, "setSourceAlphaBlendFactor:", B[blend][2]); set(a, "setDestinationAlphaBlendFactor:", B[blend][3]); }
        }
        p = save(k, draw_state(d, 0));
    }
    put(enc, "setRenderPipelineState:", p);
}
static void input(int i, id t) { SEND(void, enc, "setFragmentTexture:atIndex:", id, ul), t, i); }
static void numbers(float a, float b, float c, float d) { float k[4] = {a, b, c, d}; SEND(void, enc, "setFragmentBytes:length:atIndex:", const void *, ul, ul), k, 16, 0); }
static void draw(int primitive, ul first, ul count, ul instances) { SEND(void, enc, "drawPrimitives:vertexStart:vertexCount:instanceCount:", ul, ul, ul, ul), primitive, first, count, instances); }
static void full(const char *f, int blend) { state("v_full", f, blend); draw(4, 0, 4, 1); }
static void rects(const char *f, int blend, int n, const float *r) { state("v_rect", f, blend); SEND(void, enc, "setVertexBytes:length:atIndex:", const void *, ul, ul), r, n * 16, 1); draw(4, 0, 4, n); }
static id sampler(int filter, int mip, int address, int aniso) {
    id d = make("MTLSamplerDescriptor"); set(d, "setMinFilter:", filter); set(d, "setMagFilter:", filter); set(d, "setMipFilter:", mip); set(d, "setSAddressMode:", address); set(d, "setTAddressMode:", address); set(d, "setMaxAnisotropy:", aniso ? aniso : 1);
    set(d, "setBorderColor:", 2); set(d, "setSupportArgumentBuffers:", 1); return with(dev, "newSamplerStateWithDescriptor:", d);
}
static void kernel(const char *name, int n, id *t, int w, int h, int gw, int gh, int block) {
    id p = saved(name); if (!p) p = save(name, kernel_state(function(lib, name), 0)); id e = get(cb, "computeCommandEncoder"); put(e, "setComputePipelineState:", p);
    for (int i = 0; i < n; i++) SEND(void, e, "setTexture:atIndex:", id, ul), t[i], i);
    if (block) SEND(void, e, "setImageblockWidth:height:", ul, ul), gw, gh);
    for (int i = 0; i < 3; i++) if (buffers[i]) SEND(void, e, "setBuffer:offset:atIndex:", id, ul, ul), buffers[i], 0, i);
    if (!strcmp(name, "n_group")) SEND(void, e, "setThreadgroupMemoryLength:atIndex:", ul, ul), 32, 0);
    for (int i = 0; i < 96 && buffers[1]; i++) if (textures[i]) SEND(void, e, "useResource:usage:", id, ul), textures[i], 1);
    SEND(void, e, "dispatchThreadgroups:threadsPerThreadgroup:", Size, Size), (Size){(w + gw - 1) / gw, (h + gh - 1) / gh, 1}, (Size){gw, gh, 1}); get(e, "endEncoding");
}

/* The scenes. Each has a function, four numbers and a picture `out`, which it draws in full */
typedef struct { char name[80]; void (*run)(int, int, int, int); int a, b, c, d, f, w, h; } Scene;
static Scene scenes[900]; static int nscenes; static const Scene *S; static id out;
static void add(void (*run)(int, int, int, int), int a, int b, int c, int d, int f, int w, int h, const char *name, ...) {
    if (nscenes == N(scenes)) { fprintf(stderr, "too many scenes\n"); exit(1); }
    Scene *s = &scenes[nscenes++]; va_list v; va_start(v, name); vsnprintf(s->name, sizeof s->name, name, v); va_end(v); s->run = run; s->a = a; s->b = b; s->c = c; s->d = d; s->f = f; s->w = w; s->h = h;
}
static void source(int slot, int f, int w, int h) { if (!textures[slot]) { texture(slot, (Tex){f, w, h, 1, PRIVATE, 0, 0, 0}); pass(textures[slot], f, 2, w, h); full("f_scene", NONE); end(); } }
static void show(id t, const char *f) { pass(out, S->f, 2, S->w, S->h); input(0, t); full(f, NONE); end(); }

/* blur: a: format, b: 0 by passes or 1 by kernels, c: levels, d: the size of a group. The first level is the size of the picture */
static void blur(int f, int by, int levels, int group) {
    int w = S->w, h = S->h; source(0, f, w, h); id chain = texture(1, (Tex){f, w, h, levels, PRIVATE, 0, 0, 0}); id t[2] = {textures[0], 0};
    for (int l = 0; l < levels; l++) {
        int lw = w >> l ? w >> l : 1, lh = h >> l ? h >> l : 1; id to = level(2 + l, chain, f, l); t[1] = to;
        if (by) kernel("k_down", 2, t, lw, lh, group, group, 0); else { pass(to, f, 0, lw, lh); input(0, t[0]); full("f_down", NONE); end(); } t[0] = to;
    }
    id back = texture(20, (Tex){f, w, h, levels, PRIVATE, 0, 0, 0});
    for (int l = levels - 2; l >= 0; l--) { int lw = w >> l ? w >> l : 1, lh = h >> l ? h >> l : 1; id to = level(21 + l, back, f, l); t[1] = to; if (by) kernel("k_up", 2, t, lw, lh, group, group, 0); else { pass(to, f, 0, lw, lh); input(0, t[0]); full("f_up", NONE); end(); } t[0] = to; }
    show(t[0], "f_near");
}
/* mips: all levels by Metal's own command, then one read. a: format, b: level in quarters, c: address mode, d: 0 the level by number, 1 by the step of the place, 2 the same with anisotropy */
static void mips(int f, int quarter, int address, int how) {
    int n = 0; while ((S->w > S->h ? S->w : S->h) >> n) n++;
    id t = texture(1, (Tex){f, S->w, S->h, n, PRIVATE, 0, 0, 0}); begin(1, &(Target){t, f, 2, 1, 0, 0}, S->w, S->h); full("f_scene", NONE); end();
    id b = get(cb, "blitCommandEncoder"); put(b, "generateMipmapsForTexture:", t); get(b, "endEncoding");
    pass(out, S->f, 2, S->w, S->h); input(0, t); SEND(void, enc, "setFragmentSamplerState:atIndex:", id, ul), sampler(1, 2, address, how == 2 ? 8 : 1), 0);
    if (how) { numbers(0, -.5, 2.25, 1.5); full("f_auto", NONE); } else { numbers(quarter / 4., -.4, 1.8, 0); full("f_level", NONE); } end();
}
/* layers: a: format, b: the order, c: 1 when a later pass loads the target, d: 1 when the program itself wrote a part of the target in between */
static void layers(int f, int order, int load, int touched) {
    id t = texture(0, (Tex){f, S->w, S->h, 1, touched ? SHARED : PRIVATE, 0, 0, 0}); float r[24][4]; seed = 77 + order;
    for (int i = 0; i < 24; i++) { r[i][0] = rnd() % (S->w * 3 / 4); r[i][1] = rnd() % (S->h * 3 / 4); r[i][2] = 5 + rnd() % (S->w / 2); r[i][3] = 5 + rnd() % (S->h / 2); }
    const char *k[3] = {"f_layer", "f_round", "f_soft"}; pass(t, f, 2, S->w, S->h); full("f_scene", NONE);
    for (int i = 0; i < 6; i++) { if (load && i) { end(); pass(t, f, 1, S->w, S->h); } rects(k[(i + order) % 3], 1 + (order > 2 ? (i * order) % 4 : 0), 4, r[i * 4]); }
    end(); show(t, "f_near");
}
/* The first commit draws, the program writes a corner itself, a second commit loads the target and blends */
static id commit(void) { get(cb, "commit"); get(cb, "waitUntilCompleted"); if (num(cb, "status") != 4) _exit(98); return cb = get(queue, "commandBuffer"); }
static void touched(int f, int size, int b, int c) {
    (void)b; (void)c; id t = texture(0, (Tex){f, size, size, 1, SHARED, 0, 0, 0}); pass(t, f, 2, size, size); full("f_scene", NONE); end(); commit();
    static uint32_t mine[32 * 32]; for (int i = 0; i < 1024; i++) mine[i] = 0xff000000u | (i * 8191u); SEND(void, t, "replaceRegion:mipmapLevel:withBytes:bytesPerRow:", Region, ul, const void *, ul), (Region){size / 2 + 3, size / 2 + 5, 0, 32, 32, 1}, 0, mine, 128);
    float r[4] = {size / 2., size / 2., 20, 50}; pass(t, f, 1, size, size); rects("f_layer", OVER, 1, r); end(); commit(); pass(out, S->f, 2, S->w, S->h); input(0, t); numbers(size / 2., 0, 1, 0); full("f_pixels", NONE); end();
}
static void glass(int f, int levels, int a, int b) {
    (void)a; (void)b; int w = S->w, h = S->h; source(0, f, w, h); id t = textures[0];
    for (int l = 1; l <= levels; l++) { id to = texture(l, (Tex){f, w >> l, h >> l, 1, PRIVATE, 0, 0, 0}); pass(to, f, 0, w >> l, h >> l); input(0, t); full("f_down", NONE); end(); t = to; }
    pass(out, S->f, 2, w, h); input(0, textures[0]); full("f_near", NONE); float r[8] = {w * .1f, h * .15f, w * .8f, h * .5f, w * .3f, h * .55f, w * .4f, h * .4f};
    rects("f_soft", OVER, 2, r); input(1, t); SEND(void, enc, "setFragmentBytes:length:atIndex:", const void *, ul, ul), target, 8, 0); rects("f_glass", OVER, 2, r); end();
}
/* formats: random bytes of a format, read. a: format, b: 0 nearest 1 linear 2 bicubic 3 gather, c: 1 through a copy that the GPU keeps in its own layout */
static void format(int f, int how, int own, int d) {
    (void)d; int w = 48, h = 40; id t = noise(0, f, w, h);
    if (own) { id p = texture(1, (Tex){f, w, h, 1, PRIVATE, 0, 0, 0}), b = get(cb, "blitCommandEncoder"); SEND(void, b, "copyFromTexture:toTexture:", id, id), t, p); get(b, "endEncoding"); t = p; }
    pass(out, S->f, 2, S->w, S->h); input(0, t); numbers(0, how == 2 ? -.1 : 0, how == 2 ? 1.2 : 1, 0); full(how == 0 ? "f_near" : how == 1 ? "f_stretch" : how == 2 ? "f_bicubic" : "f_gather", NONE); end();
}
static void drawn(int f, int size, int b, int c) { (void)b; (void)c; int w = S->w, h = S->h; id t = texture(0, (Tex){f, w, h, 1, PRIVATE, 0, 0, 0}); pass(t, f, 2, w, h); full("f_wide", NONE); float r[8] = {3, 5, w * .5f, h * .5f, w * .4f, h * .3f, w * .5f, h * .6f}; if (size) rects("f_layer", OVER, 2, r); end(); show(t, "f_near"); }
/* planes: a surface of two planes, 4:2:0. a: 8 or 10 bits */
static void planes(int bits, int a, int b, int c) {
    (void)a; (void)b; (void)c;
    if (!textures[0]) {
        id p = make("NSMutableDictionary"), info = make("NSMutableArray"); id nf = objc_class("NSNumber"); int z = bits > 8 ? 2 : 1;
        #define PUT(o, v, k) SEND(void, o, "setObject:forKey:", id, id), SEND(id, nf, "numberWithInt:", int), v), str(k))
        PUT(p, 64, "IOSurfaceWidth"); PUT(p, 64, "IOSurfaceHeight"); PUT(p, bits > 8 ? 0x78343230 : 0x34323076, "IOSurfacePixelFormat");
        for (int i = 0; i < 2; i++) { id q = make("NSMutableDictionary"); PUT(q, 64 >> i, "IOSurfacePlaneWidth"); PUT(q, 64 >> i, "IOSurfacePlaneHeight"); PUT(q, z << i, "IOSurfacePlaneBytesPerElement"); put(info, "addObject:", q); }
        SEND(void, p, "setObject:forKey:", id, id), info, str("IOSurfacePlaneInfo")); id s = with(get(objc_class("IOSurface"), "alloc"), "initWithProperties:", p);
        for (int i = 0; i < 2; i++) { id d = make("MTLTextureDescriptor"); set(d, "setPixelFormat:", bits > 8 ? (i ? RG16 : R16) : (i ? RG8 : R8)); set(d, "setWidth:", 64 >> i); set(d, "setHeight:", 64 >> i); set(d, "setUsage:", 5); set(d, "setStorageMode:", SHARED);
            textures[i] = SEND(id, dev, "newTextureWithDescriptor:iosurface:plane:", id, id, ul), d, s, i); }
    }
    for (int i = 0; i < 2; i++) { pass(textures[i], bits > 8 ? (i ? RG16 : R16) : (i ? RG8 : R8), 2, 64 >> i, 64 >> i); full("f_scene", NONE); end(); }
    pass(out, S->f, 2, S->w, S->h); input(0, textures[0]); input(1, textures[1]); full("f_planes", NONE); end();
}
/* tile: the same target drawn again and again in one pass. a: format, b: draws, c: 0 blending, 1 reads of the target, 2 a second target that is not stored, 3 both in turn, 4 a function over the tile in between, 5 one that saves it */
static void tile(int f, int draws, int how, int d) {
    (void)d; int w = S->w, h = S->h; id t = texture(0, (Tex){f, w, h, 1, PRIVATE, 0, 0, 0}), copy = how == 5 ? texture(2, (Tex){RGBA16F, w, h, 1, PRIVATE, 0, 0, 0}) : 0; float r[4]; seed = 5;
    Target a[2] = {{t, f, 2, 1, 0, 0}, {0, RGBA16F, 2, 0, 0, 0}}; if (how == 2) a[1].t = texture(1, (Tex){RGBA16F, w, h, 1, MEMORYLESS, 0, 0, 0}); begin(how == 2 ? 2 : 1, a, w, h);
    if (how != 2) full("f_scene", NONE);
    for (int i = 0; i < draws; i++) {
        r[0] = rnd() % (w * 3 / 4); r[1] = rnd() % (h * 3 / 4); r[2] = 5 + rnd() % (w / 2); r[3] = 5 + rnd() % (h / 2);
        if (how == 2) rects("f_side", NONE, 1, r); else if (how == 1 || (how == 3 && i & 1)) rects("f_fetch", NONE, 1, r); else rects("f_layer", i % 3 ? OVER : ADD, 1, r);
        if (how >= 4 && (how == 5 ? i == draws - 1 : i % 4 == 3)) {
            char k[40]; const char *n = how == 5 ? "t_save" : "t_swap"; snprintf(k, 40, "%s %d", n, f); id p = saved(k), e = 0;
            if (!p) { id x = make("MTLTileRenderPipelineDescriptor"); put(x, "setTileFunction:", function(lib, n)); set(at(get(x, "colorAttachments"), 0), "setPixelFormat:", f); set(x, "setThreadgroupSizeMatchesTileSize:", 1); p = save(k, SEND(id, dev, "newRenderPipelineStateWithTileDescriptor:options:reflection:error:", id, ul, id, id *), x, 0, 0, &e)); }
            put(enc, "setRenderPipelineState:", p); if (copy) SEND(void, enc, "setTileTexture:atIndex:", id, ul), copy, 0); SEND(void, enc, "dispatchThreadsPerTile:", Size), (Size){num(enc, "tileWidth"), num(enc, "tileHeight"), 1});
        }
    }
    if (how == 2) full("f_join", NONE);
    end(); show(copy ? copy : t, "f_near");
}
/* block: a kernel that writes blocks of the tile. a: format, b, c: the block, d: 0 made, 1 blurred from a picture, 2 no block (each thread writes its pixel), 3 into level 1 of a texture */
static void block(int f, int bw, int bh, int how) {
    int w = S->w, h = S->h; id t = texture(0, (Tex){f, how == 3 ? w * 2 : w, how == 3 ? h * 2 : h, how == 3 ? 2 : 1, PRIVATE, 0, 0, 0}); if (how == 3) t = level(3, t, f, 1); id a[2] = {t, 0}; if (how == 1) { source(1, RGBA16F, w, h); a[0] = textures[1]; a[1] = t; }
    kernel(how == 1 ? "k_block_blur" : how == 2 ? "k_scene" : f == R32F ? "k_block_float" : "k_block", how == 1 ? 2 : 1, a, w, h, bw, bh, how != 2); show(t, "f_near");
}
static void readwrite(int f, int b, int c, int d) { (void)b; (void)c; (void)d; id t = texture(0, (Tex){f, S->w, S->h, 1, PRIVATE, 0, 0, 0}); pass(t, f, 2, S->w, S->h); full("f_scene", NONE); end(); kernel("k_add", 1, &t, S->w, S->h, 8, 8, 0); show(t, "f_near"); }
/* reads: a picture of 64 by 64 with one sampler. a: format, b: 0 nearest, 1 linear, c: address mode, d: 0 places from 0 to 1, 1 bicubic, 2 places in pixels */
static void reads(int f, int filter, int address, int how) {
    source(0, f, 61, 47); pass(out, S->f, 2, S->w, S->h); input(0, textures[0]); if (how) { numbers(0, how == 1 ? -.15 : -3.5, how == 1 ? 1.3 : 1.1, 0); full(how == 1 ? "f_bicubic" : "f_pixels", NONE); }
    else { SEND(void, enc, "setFragmentSamplerState:atIndex:", id, ul), sampler(filter, 0, address, 1), 0); numbers(0, -.6, 2.2, 0); full("f_level", NONE); } end();
}
/* cubic: the bicubic filter in other forms. a: 0 a level by number, 1 an array, 2 a plain texture and an array in one program, 3 a kernel, 4 a smaller picture */
static void cubic(int how, int b, int c, int d) {
    (void)b; (void)c; (void)d; source(0, RGBA16F, 61, 47); id layers = 0;
    if (how == 0) { layers = texture(1, (Tex){RGBA16F, 64, 48, 3, PRIVATE, 0, 0, 0}); for (int l = 0; l < 3; l++) { begin(1, &(Target){layers, RGBA16F, 2, 1, l, 0}, 64 >> l, 48 >> l); input(0, textures[0]); full("f_lin", NONE); end(); } }
    if (how == 1 || how == 2) { layers = textures[1]; if (!layers) { layers = texture(1, (Tex){RGBA8, 32, 24, 1, SHARED, 3, 4, 0}); static uint32_t p[32 * 24]; seed = 8; for (int l = 0; l < 4; l++) { for (int i = 0; i < 32 * 24; i++) p[i] = rnd(); upload(layers, 0, l, RGBA8, 32, 24, p); } } }
    if (how == 3) { id t[2] = {textures[0], out}; kernel("k_cubic", 2, t, S->w, S->h, 8, 8, 0); return; }
    pass(out, S->f, 2, S->w, S->h); input(0, how == 2 ? textures[0] : how == 4 ? textures[0] : layers); if (how == 2) input(1, layers); numbers(0, -.15, 1.3, 0); full(how == 0 ? "f_cubic_level" : how == 1 ? "f_cubic_array" : how == 2 ? "f_cubic_choice" : "f_bicubic", NONE); end();
}
/* bag: textures and samplers in an argument buffer. a: 0 an index for each pixel, 1 one for the draw, 2 out of a texel, 3 a kernel */
static void bag(int how, int b, int c, int d) {
    (void)b; (void)c; (void)d; static const int F[8] = {RGBA8, BGRA8, RGBA16F, RGB10A2, BGR10A2, RG11B10F, RGBA8S, R8}; const char *f = how == 0 ? "f_bag" : how == 1 ? "f_bag_one" : how == 2 ? "f_bag_texel" : "k_bag";
    if (!buffers[1]) {
        id e = SEND(id, function(lib, f), "newArgumentEncoderWithBufferIndex:", ul), 1); buffer(1, 0, num(e, "encodedLength")); SEND(void, e, "setArgumentBuffer:offset:", id, ul), buffers[1], 0);
        for (int i = 0; i < 8; i++) { source(1 + i, F[i], 20 + 6 * i, 50 - 4 * i); SEND(void, e, "setTexture:atIndex:", id, ul), textures[1 + i], i); }
        for (int i = 0; i < 4; i++) SEND(void, e, "setSamplerState:atIndex:", id, ul), sampler(i & 1, 0, i == 3 ? 5 : i, 1), 8 + i);
        uint32_t n[32]; seed = 9; for (int i = 0; i < 32; i++) n[i] = rnd() % (i < 16 ? 8 : 4); buffer(2, n, sizeof n);
        uint8_t k[64]; for (int i = 0; i < 64; i++) k[i] = rnd() & 31; textures[90] = 0; id t = texture(90, (Tex){R8, 8, 8, 1, SHARED, 0, 0, 0}); upload(t, 0, 0, R8, 8, 8, k);
    }
    if (how == 3) { kernel(f, 1, &out, S->w, S->h, 8, 8, 0); return; }
    pass(out, S->f, 2, S->w, S->h); for (int i = 1; i <= 2; i++) SEND(void, enc, "setFragmentBuffer:offset:atIndex:", id, ul, ul), buffers[i], 0, i); for (int i = 1; i <= 8; i++) SEND(void, enc, "useResource:usage:stages:", id, ul, ul), textures[i], 1, 2); input(0, textures[90]); full(f, NONE); end();
}
/* size: a target of any size, drawn, then drawn over, then read. The picture is the part in the last corner */
static void size(int f, int w, int h, int over) {
    id t = texture(0, (Tex){f, w, h, 1, PRIVATE, 0, 0, 0}); pass(t, f, 2, w, h); full("f_scene", NONE); if (over) { end(); pass(t, f, 1, w, h); float r[4] = {w * .6f, h * .3f, w * .4f, h * .7f}; rects("f_layer", OVER, 1, r); } end();
    pass(out, S->f, 2, S->w, S->h); input(0, t); numbers(0, w > S->w ? 0 : 0, w > S->w || h > S->h ? 1 : 1, 0); full(w > S->w || h > S->h ? "f_stretch" : "f_near", NONE); end();
}
static void many(int f, int n, int depth, int samples) {
    (void)depth; id t = texture(0, (Tex){f, S->w, S->h, 1, PRIVATE, 0, 0, samples}); begin(1, &(Target){t, f, 2, 1, 0, samples > 1 ? out : 0}, S->w, S->h); msaa = samples > 1 ? samples : 1; state("v_many", "f_depth", NONE); draw(3, 0, n * 3, 1); end(); if (samples < 2) show(t, "f_near");
}
static void number(int which, int a, int b, int c) { (void)a; (void)b; (void)c; static const char *K[] = {"n_int", "n_long", "n_float", "n_half", "n_curves", "n_divide", "n_pack", "n_group"}; buffer(0, 0, 64); kernel(K[which], 1, &out, S->w, S->h, 8, 8, 0); }

/* damage: a target that stays is changed in parts, each in a commit of its own, as a window server does it. a: format, b: who changes it: 0 a pass with
   a scissor, 1 a kernel, 2 a copy, 3 the program, 4 all in turn, 5 nobody, and the picture is a nearest sample whose place is just between two texels, c: 0 private, 1 shared, 2 on a surface, d: width. The picture shows every fourth pixel */
static void scissor(int x, int y, int w, int h) { SEND(void, enc, "setScissorRect:", Region4), (Region4){x, y, w, h}); }
static id surface_texture(int f, int w, int h) {
    id p = make("NSMutableDictionary"), nf = objc_class("NSNumber"); PUT(p, w, "IOSurfaceWidth"); PUT(p, h, "IOSurfaceHeight"); PUT(p, f == RGBA16F ? 0x52476841 : 0x42475241, "IOSurfacePixelFormat"); PUT(p, bytes(f), "IOSurfaceBytesPerElement");
    id s = with(get(objc_class("IOSurface"), "alloc"), "initWithProperties:", p), d = make("MTLTextureDescriptor"); set(d, "setPixelFormat:", f); set(d, "setWidth:", w); set(d, "setHeight:", h); set(d, "setUsage:", 7); set(d, "setStorageMode:", SHARED);
    return SEND(id, dev, "newTextureWithDescriptor:iosurface:plane:", id, id, ul), d, s, 0);
}
static void damage(int f, int who, int where, int w) {
    int h = w * 7 / 10; id t = where == 2 ? (textures[0] ? textures[0] : (textures[0] = surface_texture(f, w, h))) : texture(0, (Tex){f, w, h, 1, where ? SHARED : PRIVATE, 0, 0, 0});
    uint32_t *at_ = SEND(uint32_t *, buffer(0, 0, 64), "contents")); pass(t, f, 2, w, h); full("f_scene", NONE); end(); commit(); seed = 41;
    for (int i = 0; i < 8 && who < 5; i++) {
        int k = who == 4 ? i % 4 : who, x = rnd() % (w - 100), y = i == 7 ? h - 61 : rnd() % (h - 90); if (k == 3 && !where) k = 1;
        if (k == 0) { pass(t, f, 1, w, h); scissor(x, y, 97, 61); float r[8] = {x - 9, y - 5, 90, 60, x + 30, y + 20, 100, 90}; rects("f_round", OVER, 2, r); end(); }
        else if (k == 1) { at_[0] = x; at_[1] = y; kernel("k_patch", 1, &t, 97, 61, 8, 8, 0); }
        else if (k == 2) { id e = get(cb, "blitCommandEncoder"); SEND(void, e, "copyFromTexture:sourceSlice:sourceLevel:sourceOrigin:sourceSize:toTexture:destinationSlice:destinationLevel:destinationOrigin:", id, ul, ul, Size, Size, id, ul, ul, Size), t, 0, 0, (Size){3, 2, 0}, (Size){97, 61, 1}, texture(1, (Tex){f, 100, 70, 1, PRIVATE, 0, 0, 0}), 0, 0, (Size){0, 0, 0});
            SEND(void, e, "copyFromTexture:sourceSlice:sourceLevel:sourceOrigin:sourceSize:toTexture:destinationSlice:destinationLevel:destinationOrigin:", id, ul, ul, Size, Size, id, ul, ul, Size), textures[1], 0, 0, (Size){0, 0, 0}, (Size){97, 61, 1}, t, 0, 0, (Size){x, y, 0}); get(e, "endEncoding"); }
        else { static uint32_t mine[97 * 61 * 2]; int n = bytes(f) / 4; for (int j = 0; j < 97 * 61 * n; j++) mine[j] = n == 2 ? 0x38003000u + (j % 97) : 0xff000000u | (j * 911u + i); SEND(void, t, "replaceRegion:mipmapLevel:withBytes:bytesPerRow:", Region, ul, const void *, ul), (Region){x, y, 0, 97, 61, 1}, 0, mine, 97 * bytes(f)); }
        commit();
    }
    show(t, who == 5 ? "f_near" : "f_fourth");
}
/* alias: two textures in the same memory of a heap, one after the other. The first is large and drawn, the second is drawn over it and read */
static void alias(int f, int second, int b, int c) {
    (void)b; (void)c; id d = make("MTLHeapDescriptor"), h; set(d, "setSize:", 4 << 20); set(d, "setStorageMode:", PRIVATE); h = with(dev, "newHeapWithDescriptor:", d);
    for (int i = 0; i < 4; i++) {
        int g = i & 1 ? second : f, w = i & 1 ? 200 : 333, hh = i & 1 ? 150 : 211; id x = make("MTLTextureDescriptor"); set(x, "setPixelFormat:", g); set(x, "setWidth:", w); set(x, "setHeight:", hh); set(x, "setUsage:", 5); set(x, "setStorageMode:", PRIVATE);
        id t = with(h, "newTextureWithDescriptor:", x); if (!t) _exit(97); pass(t, g, 2, w, hh); full("f_scene", NONE); float r[4] = {5 + 20 * i, 9, 90, 100}; rects("f_layer", OVER, 1, r); end(); commit(); if (i == 3) show(t, "f_near"); else { pass(t, g, 1, w, hh); rects("f_layer", OVER, 1, r); end(); commit(); get(t, "makeAliasable"); }
    }
}
/* view: a target drawn as one format and drawn again as its sRGB twin, then read as the first. clip: a rounded shape in the stencil cuts what is drawn */
static void view(int f, int twin, int b, int c) { (void)b; (void)c; int w = S->w, h = S->h; id t = texture(0, (Tex){f, w, h, 1, PRIVATE, 0, 0, 0}), v = level(1, t, twin, 0); pass(t, f, 2, w, h); full("f_scene", NONE); end(); pass(v, twin, 1, w, h); float r[4] = {w * .2f, h * .2f, w * .6f, h * .6f}; rects("f_layer", OVER, 1, r); end(); show(t, "f_near"); }
static void clip(int f, int samples, int b, int c) {
    (void)b; (void)c; int w = S->w, h = S->h; id t = texture(0, (Tex){f, w, h, 1, PRIVATE, 0, 0, 0}), many = samples > 1 ? texture(1, (Tex){f, w, h, 1, PRIVATE, 0, 0, samples}) : t; id d = make("MTLTextureDescriptor"); if (samples > 1) { set(d, "setTextureType:", 4); set(d, "setSampleCount:", samples); }
    set(d, "setPixelFormat:", 253); set(d, "setWidth:", w); set(d, "setHeight:", h); set(d, "setUsage:", 4); set(d, "setStorageMode:", MEMORYLESS); stencil = with(dev, "newTextureWithDescriptor:", d);
    begin(1, &(Target){many, f, 2, 1, 0, samples > 1 ? t : 0}, w, h); msaa = samples > 1 ? samples : 1;
    for (int k = 0; k < 2; k++) {
        id s = make("MTLDepthStencilDescriptor"), a = make("MTLStencilDescriptor"); set(a, "setStencilCompareFunction:", k ? 3 : 7); set(a, "setDepthStencilPassOperation:", k ? 0 : 2); put(s, "setFrontFaceStencil:", a); put(s, "setBackFaceStencil:", a);
        put(enc, "setDepthStencilState:", with(dev, "newDepthStencilStateWithDescriptor:", s)); set(enc, "setStencilReferenceValue:", 1); float r[8] = {w * .1f, h * .1f, w * .5f, h * .7f, w * .5f, h * .4f, w * .45f, h * .5f}; if (k) full("f_scene", OVER); else rects("f_clip", OVER, 2, r);
    }
    end(); get(stencil, "release"); stencil = 0; show(t, "f_near");
}

/* speed: work large enough to time. a: which */
static void speed(int which, int a, int b, int c) {
    (void)a; (void)b; (void)c; int n = 1024; float r[4] = {0, 0, n, n}; id t = texture(0, (Tex){BGRA8, n, n, 1, PRIVATE, 0, 0, 0}); id w = texture(1, (Tex){RGBA16F, n, n, 1, PRIVATE, 0, 0, 0});
    switch (which) {
    case 0: break; /* an empty command buffer */
    case 1: pass(t, BGRA8, 2, n, n); end(); break;
    case 2: pass(t, BGRA8, 2, n, n); full("f_scene", NONE); end(); break;
    case 3: pass(t, BGRA8, 2, n, n); for (int i = 0; i < 40; i++) rects("f_layer", OVER, 1, r); end(); break;
    case 4: pass(t, BGRA8, 2, n, n); for (int i = 0; i < 40; i++) rects("f_fetch", NONE, 1, r); end(); break;
    case 5: for (int i = 0; i < 40; i++) { pass(t, BGRA8, 1, n, n); rects("f_layer", OVER, 1, (float[4]){0, 0, 64, 64}); end(); } break;
    case 6: for (int i = 0; i < 40; i++) { id s = texture(2 + i, (Tex){BGRA8, 64, 64, 1, PRIVATE, 0, 0, 0}); pass(s, BGRA8, 2, 64, 64); full("f_scene", NONE); end(); } break;
    case 7: pass(t, BGRA8, 2, n, n); state("v_many", "f_depth", NONE); draw(3, 0, 60000, 1); end(); break;
    case 8: source(2, RGBA16F, n, n); pass(w, RGBA16F, 0, n, n); input(0, textures[2]); full("f_down", NONE); end(); break;
    case 9: { source(2, RGBA16F, n, n); id k[2] = {textures[2], w}; kernel("k_down", 2, k, n, n, 8, 8, 0); break; }
    case 10: kernel("k_scene", 1, &w, n, n, 8, 8, 0); break;
    case 11: kernel("k_block", 1, &w, n, n, 32, 32, 1); break;
    case 12: { source(2, RGBA16F, n, n); id k[2] = {textures[2], w}; kernel("k_block_blur", 2, k, n, n, 32, 32, 1); break; }
    case 13: { id k = texture(3, (Tex){RGBA32F, 512, 512, 1, PRIVATE, 0, 0, 0}); kernel("k_heavy", 1, &k, 512, 512, 8, 8, 0); break; }
    case 14: source(2, BGRA8, n, n); pass(w, RGBA16F, 0, n, n); input(0, textures[2]); numbers(0, -.1, 1.2, 0); full("f_bicubic", NONE); end(); break;
    case 15: { id g = texture(3, (Tex){RGBA16F, n, n, 11, PRIVATE, 0, 0, 0}), e = get(cb, "blitCommandEncoder"); put(e, "generateMipmapsForTexture:", g); get(e, "endEncoding"); break; }
    case 16: for (int i = 0; i < 40; i++) kernel("k_scene", 1, &w, 64, 64, 8, 8, 0); break;
    case 17: { id s = texture(3, (Tex){BGRA8, n, n, 1, SHARED, 0, 0, 0}), e = get(cb, "blitCommandEncoder"); SEND(void, e, "copyFromTexture:toTexture:", id, id), s, t); get(e, "endEncoding"); break; }
    case 18: { source(2, BGRA8, n, n); id g = textures[2]; pass(w, RGBA16F, 2, n, n); input(0, g); full("f_near", NONE); rects("f_soft", OVER, 1, (float[4]){100, 100, 800, 700}); input(1, g); SEND(void, enc, "setFragmentBytes:length:atIndex:", const void *, ul, ul), target, 8, 0); rects("f_glass", OVER, 1, (float[4]){100, 100, 800, 700}); end(); break; }
    }
}
static void scenes_make(void) {
    static const int BASIC[] = {BGRA8, BGRA8S, RGBA16F, RG11B10F, BGR10A2, XR64, XR32};
    static const int SIZES[][2] = {{64, 64}, {100, 76}, {129, 67}}; char k[40];
    for (int i = 0; i < 7; i++) add(drawn, BASIC[i], 0, 0, 0, RGBA16F, 100, 76, "base_%s", fname(BASIC[i]));
    for (int i = 0; i < 7; i++) for (int by = 0; by < 2; by++) for (int s = 0; s < 3; s++) if (!(by && BASIC[i] == BGRA8S)) add(blur, BASIC[i], by, 5, 8, RGBA16F, SIZES[s][0], SIZES[s][1], "blur_%s_%s_%dx%d", by ? "kernel" : "pass", fname(BASIC[i]), SIZES[s][0], SIZES[s][1]);
    for (int i = 0; i < 4; i++) add(blur, RGBA16F, 1, 7, (int[]){4, 16, 32, 5}[i], RGBA16F, 129, 67, "blur_kernel_group%d", (int[]){4, 16, 32, 5}[i]);
    for (int f = 0; f < 3; f++) for (int q = 0; q < 24; q += 5) add(mips, BASIC[f], q, 0, 0, RGBA16F, 100, 76, "mips_%s_level%d_%d", fname(BASIC[f]), q / 4, q % 4 * 25);
    static const char *WAY[] = {"clamp", "mirror_clamp", "repeat", "mirror", "zero", "border"};
    for (int w = 0; w < 6; w++) { add(mips, RGBA16F, 6, w, 0, RGBA16F, 100, 76, "mips_way_%s", WAY[w]); for (int n = 0; n < 2; n++) add(reads, BGRA8, n, w, 0, RGBA16F, 128, 96, "read_%s_%s", n ? "linear" : "nearest", WAY[w]); }
    add(mips, RGBA16F, 0, 2, 1, RGBA16F, 100, 76, "mips_auto"); add(mips, RGBA16F, 0, 2, 2, RGBA16F, 100, 76, "mips_anisotropy");
    for (int i = 0; i < 7; i++) { add(reads, BASIC[i], 1, 0, 1, RGBA16F, 128, 96, "bicubic_%s", fname(BASIC[i])); add(reads, BASIC[i], 1, 0, 2, RGBA16F, 64, 64, "pixels_%s", fname(BASIC[i])); }
    for (int i = 0; i < 5; i++) add(cubic, i, 0, 0, 0, RGBA16F, i == 4 ? 23 : 128, i == 4 ? 17 : 96, "bicubic_%s", (const char *[]){"level", "array", "choice", "kernel", "smaller"}[i]);
    for (int i = 0; i < 7; i++) for (int o = 0; o < 5; o++) for (int l = 0; l < 2; l++) if (o < 3 || i < 3) add(layers, BASIC[i], o, l, 0, RGBA16F, 100, 76, "layers_%s_order%d_%s", fname(BASIC[i]), o, l ? "load" : "clear");
    add(layers, BGRA8, 1, 1, 0, RGBA16F, 400, 300, "layers_large_load"); add(layers, BGRA8, 1, 1, 1, RGBA16F, 400, 300, "layers_large_load_shared"); add(layers, RGBA16F, 4, 1, 0, RGBA16F, 400, 300, "layers_large_load_half");
    add(touched, BGRA8, 128, 0, 0, RGBA16F, 64, 64, "touched_small"); add(touched, BGRA8, 512, 0, 0, RGBA16F, 64, 64, "touched_large");
    for (int i = 0; i < 6; i++) if (BASIC[i] != RG11B10F) for (int l = 1; l < 4; l += 2) add(glass, BASIC[i], l, 0, 0, RGBA16F, 200, 150, "glass_%s_blur%d", fname(BASIC[i]), l);
    add(glass, BGRA8, 2, 0, 0, BGRA8, 333, 217, "glass_into_bgra8"); add(glass, BGRA8, 2, 0, 0, BGR10A2, 333, 217, "glass_into_bgr10a2");
    for (int i = 0; i < N(FORMAT); i++) {
        int f = FORMAT[i].f; if (f == RGBA32U) continue;
        for (int h = 0; h < 4; h++) for (int own = 0; own < 2; own++) if (h < 2 || !own) { snprintf(k, 40, "%s%s", (const char *[]){"nearest", "linear", "bicubic", "gather"}[h], own ? "_own" : ""); add(format, f, h, own, 0, RGBA32F, 48, 40, "format_%s_%s", fname(f), k); }
        if (f < 130 && f != RGB9E5 && f != A8) add(drawn, f, 1, 0, 0, RGBA32F, 50, 43, "target_%s", fname(f)); else if (f > 500) add(drawn, f, 1, 0, 0, RGBA32F, 50, 43, "target_%s", fname(f));
    }
    add(planes, 8, 0, 0, 0, RGBA16F, 64, 64, "planes_8"); add(planes, 10, 0, 0, 0, RGBA16F, 64, 64, "planes_10");
    static const char *HOW[] = {"blend", "fetch", "side", "mix", "function", "save"};
    for (int i = 0; i < 7; i++) for (int h = 0; h < 6; h++) add(tile, BASIC[i], 16, h, 0, RGBA16F, 100, 76, "tile_%s_%s", HOW[h], fname(BASIC[i]));
    add(tile, BGRA8, 200, 0, 0, RGBA16F, 100, 76, "tile_blend_200"); add(tile, RGBA16F, 200, 3, 0, RGBA16F, 100, 76, "tile_mix_200");
    static const int B[][2] = {{8, 8}, {16, 16}, {32, 32}, {32, 16}, {16, 32}}; static const int E[][2] = {{64, 64}, {100, 76}, {33, 17}, {31, 65}};
    for (int i = 0; i < 7; i++) if (BASIC[i] != BGRA8S) for (int b = 0; b < 3; b++) for (int s = 0; s < 2; s++) add(block, BASIC[i], B[b][0], B[b][1], 0, RGBA16F, E[s + 1][0], E[s + 1][1], "block%d_%s_%dx%d", B[b][0], fname(BASIC[i]), E[s + 1][0], E[s + 1][1]);
    for (int b = 0; b < 5; b++) for (int s = 0; s < 4; s++) { add(block, RGBA16F, B[b][0], B[b][1], 1, RGBA16F, E[s][0], E[s][1], "block_blur_%dx%d_%dx%d", B[b][0], B[b][1], E[s][0], E[s][1]); if (s < 2) add(block, R32F, B[b][0], B[b][1], 0, RGBA32F, E[s][0], E[s][1], "block_r32f_%dx%d_%dx%d", B[b][0], B[b][1], E[s][0], E[s][1]); }
    for (int b = 0; b < 3; b++) { add(block, RGBA16F, B[b][0], B[b][1], 3, RGBA16F, 50, 38, "block_level1_%d", B[b][0]); add(block, BGRA8, B[b][0], B[b][1], 2, RGBA16F, 100, 76, "block_none_%d", B[b][0]); }
    static const int RW[] = {RGBA8, RGBA16F, RGBA32F, R32F, BGRA8}; for (int i = 0; i < 5; i++) add(readwrite, RW[i], 0, 0, 0, RGBA32F, 50, 43, "readwrite_%s", fname(RW[i]));
    for (int i = 0; i < 4; i++) add(bag, i, 0, 0, 0, RGBA16F, 64, 64, "bag_%s", (const char *[]){"pixel", "draw", "texel", "kernel"}[i]);
    static const int Z[][2] = {{1, 1}, {2, 3}, {31, 33}, {33, 31}, {127, 5}, {1000, 3}, {3, 1000}, {2049, 17}, {17, 2049}, {513, 511}, {1920, 1080}, {3001, 1999}, {16384, 2}};
    for (int i = 0; i < 13; i++) for (int f = 0; f < 3; f += 2) for (int o = 0; o < 2; o++) add(size, BASIC[f], Z[i][0], Z[i][1], o, RGBA16F, 64, 64, "size_%dx%d_%s_%s", Z[i][0], Z[i][1], fname(BASIC[f]), o ? "load" : "clear");
    for (int s = 1; s <= 4; s += 3) for (int n = 0; n < 3; n++) add(many, BGRA8, (int[]){50, 5000, 40000}[n], 0, s, BGRA8, 200, 150, "many_%d_samples%d", (int[]){50, 5000, 40000}[n], s);
    static const char *WHO[] = {"pass", "kernel", "copy", "program", "all"}, *WHERE[] = {"private", "shared", "surface"};
    for (int i = 0; i < 4; i++) for (int k = 0; k < 3; k++) for (int o = 0; o < 5; o++) if (!(k == 0 && o == 3) && !(k == 2 && i > 1)) { int f = (int[]){BGRA8, RGBA16F, BGR10A2, XR64}[i]; if (f == XR64 && o > 2) continue; add(damage, f, o, k, 1000, RGBA16F, 250, 175, "damage_%s_%s_%s", fname(f), WHERE[k], WHO[o]); }
    add(damage, BGRA8, 4, 2, 300, RGBA16F, 75, 52, "damage_small");
    add(damage, BGRA8, 5, 0, 1000, RGBA16F, 250, 175, "between_1000"); add(damage, BGRA8, 5, 0, 1024, RGBA16F, 256, 179, "between_1024");
    add(alias, BGRA8, RGBA16F, 0, 0, RGBA16F, 200, 150, "alias_half_after_bgra8"); add(alias, RGBA16F, BGRA8, 0, 0, RGBA16F, 200, 150, "alias_bgra8_after_half"); add(alias, RGBA16F, BGR10A2, 0, 0, RGBA16F, 200, 150, "alias_bgr10a2_after_half");
    add(view, BGRA8, BGRA8S, 0, 0, RGBA16F, 100, 76, "view_srgb_of_bgra8"); add(view, BGRA8S, BGRA8, 0, 0, RGBA16F, 100, 76, "view_bgra8_of_srgb");
    for (int i = 0; i < 4; i++) for (int s = 1; s <= 4; s += 3) add(clip, (int[]){BGRA8, RGBA16F, BGR10A2, XR64}[i], s, 0, 0, RGBA16F, 100, 76, "clip_%s_samples%d", fname((int[]){BGRA8, RGBA16F, BGR10A2, XR64}[i]), s);
    static const char *NUM[] = {"int", "long", "float", "half", "curves", "divide", "pack", "group"}; static const int NF[] = {RGBA32U, RGBA32U, RGBA32F, RGBA16F, RGBA32F, RGBA32F, RGBA32U, RGBA32U}; for (int i = 0; i < 8; i++) add(number, i, 0, 0, 0, NF[i], 64, 64, "number_%s", NUM[i]);
    static const char *SP[] = {"nothing", "clear", "fill", "40_layers", "40_reads_of_target", "40_passes_load", "40_small_passes", "20000_triangles", "blur_pass", "blur_kernel", "kernel_fill", "kernel_block32", "kernel_block32_blur", "arithmetic", "bicubic", "mipmaps", "40_small_kernels", "upload_copy", "glass"};
    for (int i = 0; i < N(SP); i++) add(speed, i, 0, 0, 0, RGBA8, 16, 16, "speed_%s", SP[i]);
}
static bool wanted(const char *n, int argc, char **argv) { bool speeds = !strncmp(n, "speed_", 6); if (argc < 1) return !speeds; for (int i = 0; i < argc; i++) if (!strncmp(n, argv[i], strlen(argv[i]))) return true; return false; }
static int by_size(const void *a, const void *b) { double x = *(const double *)a, y = *(const double *)b; return (x > y) - (x < y); }
/* One run: encode, commit, wait. Gives the seconds of the program and of the GPU */
static void run(double *wall, double *gpu) {
    id pool = pool_open(); double t = now(); cb = get(queue, "commandBuffer"); S->run(S->a, S->b, S->c, S->d); get(cb, "commit"); get(cb, "waitUntilCompleted"); *wall = now() - t;
    if (num(cb, "status") != 4) { fprintf(stderr, "the GPU failed: status %lu\n", num(cb, "status")); _exit(98); }
    *gpu = SEND(double, cb, "GPUEndTime")) - SEND(double, cb, "GPUStartTime")); pool_close(pool);
}
#define LATE 95
static void late(int s) { (void)s; _exit(LATE); }
/* The child draws or times one scene after another, from the number `first`. It tells each start and end on its output */
static int child(int first, const char *mode, const char *where, int argc, char **argv) {
    metal_open(); signal(SIGALRM, late); int runs = strcmp(mode, "time") ? 1 : atoi(where); char head[80]; snprintf(head, 80, "#define JITTER %dE-13\n", strcmp(mode, "time") ? 0 : (int)(getpid() % 100000) + 1);
    char *src = malloc(strlen(head) + strlen(SHADERS) + 1); strcpy(src, head); strcat(src, SHADERS); lib = library(src, 0);
    for (int i = first; i < nscenes; i++) {
        if (!wanted(scenes[i].name, argc, argv)) continue;
        S = &scenes[i]; printf("@%d\n", i); fflush(stdout); alarm(runs > 1 ? 60 : 25); id pool = pool_open(); memset(textures, 0, sizeof textures); memset(buffers, 0, sizeof buffers); if (runs > 1) npipes = 0;
        id o = make("MTLTextureDescriptor"); set(o, "setPixelFormat:", S->f); set(o, "setWidth:", S->w); set(o, "setHeight:", S->h); set(o, "setUsage:", S->f == BGR10A2 || S->f == BGRA8 ? 5 : 7); set(o, "setStorageMode:", SHARED); out = with(dev, "newTextureWithDescriptor:", o);
        double w, g, first_wall, first_gpu; run(&first_wall, &first_gpu);
        if (runs > 1) {
            double *a = malloc(16 * runs), *b = a + runs; for (int k = 0; k < runs; k++) { run(&w, &g); a[k] = w * 1e3; b[k] = g * 1e3; } qsort(a, runs, 8, by_size); qsort(b, runs, 8, by_size);
            printf("%s\t%.3f\t%.3f\t%.3f\t%.3f\t%.3f\t%.3f\t%.3f\t%.3f\n", S->name, first_wall * 1e3, a[runs / 2], a[0], a[runs - 1], first_gpu * 1e3, b[runs / 2], b[0], b[runs - 1]); free(a);
        } else {
            ul row = S->w * bytes(S->f); char *d = calloc(S->h, row), path[600]; SEND(void, out, "getBytes:bytesPerRow:fromRegion:mipmapLevel:", void *, ul, Region, ul), d, row, (Region){0, 0, 0, S->w, S->h, 1}, 0);
            snprintf(path, 600, "%s/%s.raw", where, S->name); FILE *f = fopen(path, "wb"); if (!f || fwrite(d, row, S->h, f) != (size_t)S->h) _exit(96); fclose(f); free(d);
            printf("{\"scene\": \"%s\", \"format\": \"%s\", \"width\": %d, \"height\": %d, \"row_bytes\": %lu}\n", S->name, fname(S->f), S->w, S->h, row);
        }
        fflush(stdout); for (int k = 0; k < 96; k++) if (textures[k]) get(textures[k], "release"); get(out, "release"); pool_close(pool);
    }
    printf("@end\n"); return 0;
}
int main(int argc, char **argv) {
    scenes_make();
    if (argc > 1 && !strcmp(argv[1], "list")) { for (int i = 0; i < nscenes; i++) puts(scenes[i].name); return 0; }
    if (argc > 4 && !strcmp(argv[1], "child")) return child(atoi(argv[2]), argv[3], argv[4], argc - 5, argv + 5);
    bool timed = argc > 2 && !strcmp(argv[1], "time"); if (argc < 3 || (!timed && strcmp(argv[1], "draw"))) { fprintf(stderr, "pictures list | draw OUT [PART...] | time RUNS [PART...]\n"); return 2; }
    FILE *index = stdout; if (!timed) { char path[600]; mkdir(argv[2], 0700); snprintf(path, 600, "%s/index.jsonl", argv[2]); index = fopen(path, "w"); if (!index) return 1; } else printf("scene\tfirst ms\tmedian\tleast\tmost\tfirst GPU ms\tmedian\tleast\tmost\n");
    for (int next = 0, done = 0, here = -1; !done; here = -1) {
        int p[2]; pipe(p); char n[20]; snprintf(n, 20, "%d", next); char *a[argc + 5]; int k = 0; a[k++] = argv[0]; a[k++] = "child"; a[k++] = n; for (int i = 1; i < argc; i++) a[k++] = argv[i]; a[k] = 0;
        posix_spawn_file_actions_t fa; posix_spawn_file_actions_init(&fa); posix_spawn_file_actions_adddup2(&fa, p[1], 1); posix_spawn_file_actions_addclose(&fa, p[0]); pid_t pid; if (posix_spawn(&pid, argv[0], &fa, 0, a, environ)) return 1; close(p[1]);
        FILE *f = fdopen(p[0], "r"); char line[2000]; bool open = false;
        while (fgets(line, sizeof line, f)) { if (!strncmp(line, "@end", 4)) done = 1; else if (*line == '@') { here = atoi(line + 1); open = true; } else { fputs(line, index); fflush(index); open = false; } }
        fclose(f); int status; waitpid(pid, &status, 0); int code = WIFEXITED(status) ? WEXITSTATUS(status) : 100 + WTERMSIG(status); if (done) break;
        if (here < 0) { fprintf(stderr, "the child ended with %d before a scene\n", code); return 1; }
        if (open) { const char *why = code == DIED ? "the process ended" : code == 98 ? "the GPU failed the job" : code == 97 ? "no pipeline or texture" : code == LATE ? "the GPU gave no answer" : "ended"; if (timed) fprintf(index, "%s\t%s\n", scenes[here].name, why); else fprintf(index, "{\"scene\": \"%s\", \"error\": \"%s, code %d\"}\n", scenes[here].name, why, code); fflush(index); }
        next = here + 1;
    }
    return 0;
}
