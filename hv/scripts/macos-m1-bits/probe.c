/* probe: our own shaders on this Mac, as compiled or with bits of our own archive flipped.
   make KIND SRC FN ARC   KIND: see cases.metal
   run  KIND SRC FN ARC OUT [off:xor,...]   writes the target (r) or the image (b), then the output buffer */
#include "metal.h"
#include <sys/stat.h>
static char *slurp(const char *p, long *n) { FILE *f = fopen(p, "rb"); if (!f) { perror(p); exit(1); } fseek(f, 0, SEEK_END); long l = ftell(f); rewind(f); char *b = malloc(l + 1); fread(b, 1, l, f); b[l] = 0; fclose(f); if (n) *n = l; return b; }
static id url(const char *p) { return SEND(id, objc_class("NSURL"), "fileURLWithPath:", id), str(p)); }
static void fail(const char *w, id e) { fprintf(stderr, "%s: %s\n", w, e ? text(get(e, "localizedDescription")) : "no text"); exit(3); }
#define N 65536
static uint32_t u4(const char *p) { uint32_t x; memcpy(&x, p, 4); return x; }
static int texts(const char *p) {
    long n; char *a = slurp(p, &n); int k = 0;
    for (long o = 0; o + 32 < n; o++) if (u4(a + o) == 0xfeedfacf && u4(a + o + 12) == 1) { long q = o + 32; for (uint32_t i = 0; i < u4(a + o + 16); i++) {
        if (u4(a + q) == 0x19) for (uint32_t j = 0; j < u4(a + q + 64); j++) { char *x = a + q + 72 + 80 * j; if (!strncmp(x, "__text", 16)) { long at = o + u4(x + 48), l = u4(x + 40); while (l && !a[at + l - 1]) l--; printf("T %d %ld ", k++, at); for (long b = 0; b < l + 1; b++) printf("%02x", (uint8_t)a[at + b]); puts(""); } }
        q += u4(a + q + 4); } }
    return 0;
}
static int cmp(char **v, int c) {
    long n, m; char *a = slurp(v[2], &n), *b = slurp(v[3], &m); if (n != m) { puts("D sizes"); return 0; } long d = 0, show = c > 4 ? atol(v[4]) : 4, first = c > 5 ? atol(v[5]) : 0, last = c > 6 ? atol(v[6]) : n / 4;
    for (long i = first; i < last; i++) if (u4(a + 4 * i) != u4(b + 4 * i)) { if (d++ < show) { float x, y; memcpy(&x, a + 4 * i, 4); memcpy(&y, b + 4 * i, 4); printf(" [%ld %08x %08x %g %g]", i, u4(a + 4 * i), u4(b + 4 * i), x, y); } }
    printf(" D %ld of %ld\n", d, last - first); return 0;
}
int main(int c, char **v) {
    if (c > 2 && !strcmp(v[1], "text")) return texts(v[2]);
    if (c > 3 && !strcmp(v[1], "cmp")) return cmp(v, c);
    if (c < 6) return 2;
    metal_open(); id pool = pool_open(); (void)pool;
    bool making = !strcmp(v[1], "make"), draw = v[2][0] == 'r'; ul fmt = 125, samples = 1;
    if (draw) { char *x = strchr(v[2], 'x'); if (v[2][1] && v[2][1] != 'x') fmt = strtoul(v[2] + 1, 0, 10); if (x) samples = strtoul(x + 1, 0, 10); }
    char *src = slurp(v[3], 0); long code = 0; id lib = library(src, &code); if (!lib) return 4;
    id f = function(lib, v[4]); if (!f) { fprintf(stderr, "no function %s\n", v[4]); return 4; }
    id d; if (draw) { d = make("MTLRenderPipelineDescriptor"); put(d, "setVertexFunction:", function(lib, "vs")); put(d, "setFragmentFunction:", f); set(at(get(d, "colorAttachments"), 0), "setPixelFormat:", fmt); if (samples > 1) set(d, "setRasterSampleCount:", samples); }
    else { d = make("MTLComputePipelineDescriptor"); put(d, "setComputeFunction:", f); }
    id ad = make("MTLBinaryArchiveDescriptor"), e = 0; char tmp[600];
    if (!making) {
        long n; char *a = slurp(v[5], &n);
        if (c > 7) for (char *p = strtok(v[7], ","); p; p = strtok(0, ",")) { long off; unsigned x; if (sscanf(p, "%ld:%x", &off, &x) != 2 || off >= n) return 2; a[off] ^= x; }
        snprintf(tmp, sizeof tmp, "%s.run", v[6]); FILE *o = fopen(tmp, "wb"); fwrite(a, 1, n, o); fclose(o); put(ad, "setUrl:", url(tmp));
    }
    id ar = SEND(id, dev, "newBinaryArchiveWithDescriptor:error:", id, id *), ad, &e); if (!ar) fail("archive", e);
    if (making) {
        bool ok = draw ? SEND(bool, ar, "addRenderPipelineFunctionsWithDescriptor:error:", id, id *), d, &e) : SEND(bool, ar, "addComputePipelineFunctionsWithDescriptor:error:", id, id *), d, &e);
        if (!ok) fail("add", e);
        if (!SEND(bool, ar, "serializeToURL:error:", id, id *), url(v[5]), &e)) fail("serialize", e);
        return 0;
    }
    put(d, "setBinaryArchives:", with(objc_class("NSArray"), "arrayWithObject:", ar));
    id p = draw ? SEND(id, dev, "newRenderPipelineStateWithDescriptor:options:reflection:error:", id, ul, id *, id *), d, 4, 0, &e) : SEND(id, dev, "newComputePipelineStateWithDescriptor:options:reflection:error:", id, ul, id *, id *), d, 4, 0, &e);
    unlink(tmp); if (!p) fail("pipeline", e);
    id in = SEND(id, dev, "newBufferWithLength:options:", ul, ul), N * 4, 0), out = SEND(id, dev, "newBufferWithLength:options:", ul, ul), N * 16, 0);
    uint32_t *w = (uint32_t *)get(in, "contents"); uint32_t s = 0x9e3779b9u;
    static const uint32_t sp[] = {0, 0x80000000, 0x3f800000, 0xbf800000, 0x7f800000, 0xff800000, 0x7fc00000, 0x7f800001, 1, 0x80000001, 0x007fffff, 0x00800000, 0x7f7fffff, 0x3f000000, 0x4b800000, 0x33800000, 0x3effffff, 0x40000000, 0x47800000, 0x38800000, 0x33000000, 0x477fe000, 0xffffffff, 0x7fffffff, 0x3c003c00, 0x7c007c00, 0x7e007e00, 0xfc00fc00, 0x00010001, 0x80018001, 0x04000400, 0x7bff7bff};
    for (int i = 0; i < N; i++) { s ^= s << 13; s ^= s >> 17; s ^= s << 5; uint32_t r = s; int m = i & 3;
        if (m == 1) { float x = (float)(int32_t)r / 268435456.0f; memcpy(&r, &x, 4); } else if (m == 2) r = sp[(r >> 7) % 32]; else if (m == 3) { float x = (float)(int32_t)r / 2147483648.0f; memcpy(&r, &x, 4); } w[i] = r; }
    memset((void *)get(out, "contents"), 0, N * 16);
    id td = SEND(id, objc_class("MTLTextureDescriptor"), "texture2DDescriptorWithPixelFormat:width:height:mipmapped:", ul, ul, ul, bool), 125, 64, 64, true); set(td, "setUsage:", 1);
    id tex = with(dev, "newTextureWithDescriptor:", td);
    for (int l = 0, z = 64; z; l++, z /= 2) { float *t = malloc(z * z * 16); for (int i = 0; i < z * z * 4; i++) { s ^= s << 13; s ^= s >> 17; s ^= s << 5; t[i] = (s >> 12) / 1048576.0f + l * 8; } Region r = {0, 0, 0, z, z, 1};
        SEND(void, tex, "replaceRegion:mipmapLevel:withBytes:bytesPerRow:", Region, ul, void *, ul), r, l, t, z * 16); free(t); }
    id cb = get(queue, "commandBuffer"), rb = 0, ot = 0; ul bpp = fmt == 125 ? 16 : fmt == 115 ? 8 : 4;
    if (draw) {
        ul usage = 1 | 2 | 4; id rd = SEND(id, objc_class("MTLTextureDescriptor"), "texture2DDescriptorWithPixelFormat:width:height:mipmapped:", ul, ul, ul, bool), fmt, 64, 64, false); set(rd, "setUsage:", usage); set(rd, "setStorageMode:", 2);
        id one = with(dev, "newTextureWithDescriptor:", rd), many = 0; if (samples > 1) { set(rd, "setTextureType:", 4); set(rd, "setSampleCount:", samples); many = with(dev, "newTextureWithDescriptor:", rd); }
        id pd = get(objc_class("MTLRenderPassDescriptor"), "renderPassDescriptor"), a0 = at(get(pd, "colorAttachments"), 0); put(a0, "setTexture:", many ? many : one); set(a0, "setLoadAction:", 2); Colour cc = {0.25, 0.5, 0.75, 1}; SEND(void, a0, "setClearColor:", Colour), cc);
        if (many) { put(a0, "setResolveTexture:", one); set(a0, "setStoreAction:", 2); } else set(a0, "setStoreAction:", 1);
        id en = with(cb, "renderCommandEncoderWithDescriptor:", pd); put(en, "setRenderPipelineState:", p);
        SEND(void, en, "setVertexBuffer:offset:atIndex:", id, ul, ul), in, 0, 0); SEND(void, en, "setFragmentBuffer:offset:atIndex:", id, ul, ul), in, 0, 0); SEND(void, en, "setFragmentBuffer:offset:atIndex:", id, ul, ul), out, 0, 1); SEND(void, en, "setFragmentTexture:atIndex:", id, ul), tex, 0);
        SEND(void, en, "drawPrimitives:vertexStart:vertexCount:", ul, ul, ul), 3, 0, 3); get(en, "endEncoding");
        rb = SEND(id, dev, "newBufferWithLength:options:", ul, ul), 64 * 64 * bpp, 0); id bl = get(cb, "blitCommandEncoder"); Size z = {64, 64, 1}; Size o = {0, 0, 0};
        SEND(void, bl, "copyFromTexture:sourceSlice:sourceLevel:sourceOrigin:sourceSize:toBuffer:destinationOffset:destinationBytesPerRow:destinationBytesPerImage:", id, ul, ul, Size, Size, id, ul, ul, ul), one, 0, 0, o, z, rb, 0, 64 * bpp, 4096 * bpp); get(bl, "endEncoding");
    } else {
        id en = get(cb, "computeCommandEncoder"); put(en, "setComputePipelineState:", p); SEND(void, en, "setBuffer:offset:atIndex:", id, ul, ul), in, 0, 0); SEND(void, en, "setBuffer:offset:atIndex:", id, ul, ul), out, 0, 1); SEND(void, en, "setTexture:atIndex:", id, ul), tex, 0); SEND(void, en, "setThreadgroupMemoryLength:atIndex:", ul, ul), 4096, 0);
        Size g = {N, 1, 1}, t = {64, 1, 1};
        if (v[2][0] == 'b') { id od = SEND(id, objc_class("MTLTextureDescriptor"), "texture2DDescriptorWithPixelFormat:width:height:mipmapped:", ul, ul, ul, bool), 115, 128, 128, false); set(od, "setUsage:", 3); set(od, "setStorageMode:", 0); ot = with(dev, "newTextureWithDescriptor:", od);
            SEND(void, en, "setTexture:atIndex:", id, ul), ot, 1); SEND(void, en, "setImageblockWidth:height:", ul, ul), 32, 32); g = (Size){64, 64, 1}; t = (Size){v[2][1] ? 16 : 32, v[2][1] ? 16 : 32, 1}; }
        SEND(void, en, "dispatchThreads:threadsPerThreadgroup:", Size, Size), g, t); get(en, "endEncoding");
    }
    get(cb, "commit"); get(cb, "waitUntilCompleted"); id err = get(cb, "error"); if (err) fail("gpu", err);
    FILE *o = fopen(v[6], "wb"); if (ot) { char *b = malloc(131072); Region r = {0, 0, 0, 128, 128, 1}; SEND(void, ot, "getBytes:bytesPerRow:fromRegion:mipmapLevel:", void *, ul, Region, ul), b, 1024, r, 0); fwrite(b, 1, 131072, o); } if (rb) fwrite((void *)get(rb, "contents"), 1, 4096 * bpp, o); fwrite((void *)get(out, "contents"), 1, N * 16, o); fclose(o); return 0;
}
