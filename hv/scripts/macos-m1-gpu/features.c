/* features.c (card #3630): asks Metal for every public feature and limit, and makes a test object where there is no query.
     features            one line for each question: name, tab, answer
   A question that ends the process is answered "abort", and a new process goes on behind it. It asks for no serial number, no
   registry identifier and no name of the machine. */
#include "metal.h"

static int from, count;
static char key[160];
static id pool;
static bool open_item;
static void answer(const char *f, ...) {
    va_list a; va_start(a, f); printf("%s\t", key); vprintf(f, a); va_end(a); printf("\n"); fflush(stdout);
}
/* ASK("name", ...) { body } runs the body when it is this question's turn. "@n" tells the parent where the child is */
static bool turn(const char *f, ...) {
    if (open_item) { pool_close(pool); open_item = false; }
    if (count++ < from) return false;
    va_list a; va_start(a, f); vsnprintf(key, sizeof key, f, a); va_end(a);
    printf("@%d\t%s\n", count, key); fflush(stdout); pool = pool_open(); return open_item = true;
}
#define ASK(...) for (bool once = turn(__VA_ARGS__); once; once = false)
static const char *said(bool b) { return b ? "yes" : "no"; }
static void result(id o, long code) { if (o) answer("yes"); else answer("no, error %ld", code); }

typedef struct { const char *name; int n; } Named;
static const Named FORMAT[] = {{"A8Unorm", 1}, {"R8Unorm", 10}, {"R8Unorm_sRGB", 11}, {"R8Snorm", 12}, {"R8Uint", 13}, {"R8Sint", 14}, {"R16Unorm", 20},
    {"R16Snorm", 22}, {"R16Uint", 23}, {"R16Sint", 24}, {"R16Float", 25}, {"RG8Unorm", 30}, {"RG8Unorm_sRGB", 31}, {"RG8Snorm", 32}, {"RG8Uint", 33},
    {"RG8Sint", 34}, {"B5G6R5Unorm", 40}, {"A1BGR5Unorm", 41}, {"ABGR4Unorm", 42}, {"BGR5A1Unorm", 43}, {"R32Uint", 53}, {"R32Sint", 54}, {"R32Float", 55},
    {"RG16Unorm", 60}, {"RG16Snorm", 62}, {"RG16Uint", 63}, {"RG16Sint", 64}, {"RG16Float", 65}, {"RGBA8Unorm", 70}, {"RGBA8Unorm_sRGB", 71},
    {"RGBA8Snorm", 72}, {"RGBA8Uint", 73}, {"RGBA8Sint", 74}, {"BGRA8Unorm", 80}, {"BGRA8Unorm_sRGB", 81}, {"RGB10A2Unorm", 90}, {"RGB10A2Uint", 91},
    {"RG11B10Float", 92}, {"RGB9E5Float", 93}, {"BGR10A2Unorm", 94}, {"RG32Uint", 103}, {"RG32Sint", 104}, {"RG32Float", 105}, {"RGBA16Unorm", 110},
    {"RGBA16Snorm", 112}, {"RGBA16Uint", 113}, {"RGBA16Sint", 114}, {"RGBA16Float", 115}, {"RGBA32Uint", 123}, {"RGBA32Sint", 124}, {"RGBA32Float", 125},
    {"BC1_RGBA", 130}, {"BC2_RGBA", 132}, {"BC3_RGBA", 134}, {"BC4_RUnorm", 140}, {"BC5_RGUnorm", 142}, {"BC6H_RGBFloat", 150}, {"BC7_RGBAUnorm", 152},
    {"PVRTC_RGBA_4BPP", 166}, {"EAC_R11Unorm", 170}, {"EAC_RG11Unorm", 174}, {"EAC_RGBA8", 178}, {"ETC2_RGB8", 180}, {"ETC2_RGB8A1", 182},
    {"ASTC_4x4_sRGB", 186}, {"ASTC_4x4_LDR", 204}, {"ASTC_12x12_LDR", 218}, {"ASTC_4x4_HDR", 222}, {"ASTC_12x12_HDR", 236}, {"GBGR422", 240}, {"BGRG422", 241},
    {"Depth16Unorm", 250}, {"Depth32Float", 252}, {"Stencil8", 253}, {"Depth24Unorm_Stencil8", 255}, {"Depth32Float_Stencil8", 260}, {"X32_Stencil8", 261},
    {"X24_Stencil8", 262}, {"BGRA10_XR", 552}, {"BGRA10_XR_sRGB", 553}, {"BGR10_XR", 554}, {"BGR10_XR_sRGB", 555}};
#define N(a) (int)(sizeof(a) / sizeof *(a))

static id texture_descriptor(ul type, ul format, ul w, ul h, ul usage) {
    id d = make("MTLTextureDescriptor"); set(d, "setTextureType:", type); set(d, "setPixelFormat:", format); set(d, "setWidth:", w); set(d, "setHeight:", h);
    set(d, "setUsage:", usage); set(d, "setStorageMode:", 2); return d;
}
static void texture(ul type, ul format, ul w, ul h, ul usage, ul samples, ul depth, ul layers) {
    id d = texture_descriptor(type, format, w, h, usage);
    if (samples > 1) set(d, "setSampleCount:", samples);
    if (depth > 1) set(d, "setDepth:", depth);
    if (layers > 1) set(d, "setArrayLength:", layers);
    answer(said(with(dev, "newTextureWithDescriptor:", d)));
}
static const char *BASE = "#include <metal_stdlib>\nusing namespace metal;\n"
    "vertex float4 v(uint i [[vertex_id]]) { return float4(float(i & 1) * 2 - 1, float(i >> 1) * 2 - 1, 0, 1); }\n"
    "fragment float4 f() { return 0.5; }\nfragment uint4 fu() { return 1; }\nfragment int4 fi() { return 1; }\n"
    "kernel void k(device uint *o [[buffer(0)]], uint i [[thread_position_in_grid]]) { o[i] = i; }\n";
static id base_library(void) { static id l; return l ? l : (l = library(BASE, 0)); }
static bool whole(const char *n) { size_t s = strlen(n); return s > 4 && (!strcmp(n + s - 4, "Uint") || !strcmp(n + s - 4, "Sint")); }
static id colour_pipeline(const char *name, ul format, bool blend, ul samples, ul targets) {
    id d = make("MTLRenderPipelineDescriptor"), l = base_library(); size_t s = strlen(name);
    put(d, "setVertexFunction:", function(l, "v")); put(d, "setFragmentFunction:", function(l, !whole(name) ? "f" : name[s - 4] == 'U' ? "fu" : "fi"));
    for (ul i = 0; i < targets; i++) { id a = at(get(d, "colorAttachments"), i); set(a, "setPixelFormat:", format); if (blend) { set(a, "setBlendingEnabled:", 1); set(a, "setDestinationRGBBlendFactor:", 5); } }
    set(d, "setRasterSampleCount:", samples); return d;
}

/* What a program may use: a source of our own that needs one thing. K: a kernel, F: a fragment function, T: a tile function */
static const struct { const char *name; char kind; const char *source; } SHADER[] = {
    {"simd_sum", 'K', "kernel void m(device float *o [[buffer(0)]], uint i [[thread_position_in_grid]]) { o[i] = simd_sum(o[i]); }"},
    {"simd_prefix", 'K', "kernel void m(device float *o [[buffer(0)]], uint i [[thread_position_in_grid]]) { o[i] = simd_prefix_exclusive_sum(o[i]); }"},
    {"simd_shuffle", 'K', "kernel void m(device float *o [[buffer(0)]], uint i [[thread_position_in_grid]]) { o[i] = simd_shuffle_down(o[i], 1); }"},
    {"simd_shuffle_and_fill", 'K', "kernel void m(device float *o [[buffer(0)]], uint i [[thread_position_in_grid]]) { o[i] = simd_shuffle_and_fill_down(o[i], 0.0, 1); }"},
    {"simd_ballot", 'K', "kernel void m(device uint *o [[buffer(0)]], uint i [[thread_position_in_grid]]) { o[i] = uint(uint64_t(simd_active_threads_mask())); }"},
    {"quad_sum", 'K', "kernel void m(device float *o [[buffer(0)]], uint i [[thread_position_in_grid]]) { o[i] = quad_sum(o[i]); }"},
    {"simdgroup_matrix", 'K', "kernel void m(device float *o [[buffer(0)]]) { simdgroup_float8x8 a, b; a = simdgroup_float8x8(2.0); simdgroup_load(b, o); a = a * b; simdgroup_store(a, o); }"},
    {"simd_in_fragment", 'F', "fragment float4 m(float4 p [[position]]) { return simd_sum(p.x); }"},
    {"quad_in_fragment", 'F', "fragment float4 m(float4 p [[position]]) { return quad_shuffle_xor(p.x, 1u); }"},
    {"atomic_float_add", 'K', "kernel void m(device atomic_float *o [[buffer(0)]]) { atomic_fetch_add_explicit(o, 1.0, memory_order_relaxed); }"},
    {"atomic_float_threadgroup", 'K', "kernel void m(device float *o [[buffer(0)]], threadgroup atomic_float *g [[threadgroup(0)]]) { atomic_store_explicit(g, 1.0, memory_order_relaxed); o[0] = atomic_load_explicit(g, memory_order_relaxed); }"},
    {"atomic_ulong_max", 'K', "kernel void m(device atomic_ulong *o [[buffer(0)]]) { atomic_max_explicit(o, ulong(1), memory_order_relaxed); }"},
    {"texture_atomic", 'K', "kernel void m(texture2d<uint, access::read_write> t [[texture(0)]]) { t.atomic_fetch_add(uint2(0), uint4(1)); }"},
    {"texture_buffer", 'K', "kernel void m(device float4 *o [[buffer(0)]], texture_buffer<float> t [[texture(0)]]) { o[0] = t.read(3u); }"},
    {"texture_read_write", 'K', "kernel void m(texture2d<float, access::read_write> t [[texture(0)]]) { t.write(t.read(uint2(1)) * 0.5, uint2(0)); }"},
    {"texture_cube_array", 'F', "fragment float4 m(float4 p [[position]], texturecube_array<float> t [[texture(0)]]) { return t.sample(sampler(filter::linear), p.xyz, 1); }"},
    {"texture_query_lod", 'F', "fragment float4 m(float4 p [[position]], texture2d<float> t [[texture(0)]]) { return t.calculate_clamped_lod(sampler(filter::linear), p.xy); }"},
    {"texture_bicubic", 'F', "fragment float4 m(float4 p [[position]], texture2d<float> t [[texture(0)]]) { return t.sample(sampler(filter::bicubic), p.xy); }"},
    {"texture_sample_offset_gather", 'F', "fragment float4 m(float4 p [[position]], texture2d<float> t [[texture(0)]]) { return t.gather(sampler(filter::linear), p.xy, int2(1), component::y); }"},
    {"texture_gradient_cube", 'F', "fragment float4 m(float4 p [[position]], texturecube<float> t [[texture(0)]]) { return t.sample(sampler(filter::linear), p.xyz, gradientcube(p.xyz, p.yzx)); }"},
    {"texture_sparse_sample", 'F', "fragment float4 m(float4 p [[position]], texture2d<float> t [[texture(0)]]) { sparse_color<float4> c = t.sparse_sample(sampler(filter::linear), p.xy); return c.resident() ? c.value() : 0; }"},
    {"depth_compare_gradient", 'F', "fragment float4 m(float4 p [[position]], depth2d<float> t [[texture(0)]]) { return t.sample_compare(sampler(filter::linear, compare_func::less), p.xy, 0.5, gradient2d(p.xy, p.yx)); }"},
    {"msaa_depth_array", 'F', "fragment float4 m(float4 p [[position]], depth2d_ms_array<float> t [[texture(0)]]) { return t.read(uint2(p.xy), 1, 0); }"},
    {"barycentric", 'F', "fragment float4 m(float3 b [[barycentric_coord]]) { return b.xyzx; }"},
    {"primitive_id", 'F', "fragment float4 m(uint i [[primitive_id]]) { return i; }"},
    {"front_facing", 'F', "fragment float4 m(bool i [[front_facing]]) { return i; }"},
    {"sample_mask_post_depth", 'F', "[[early_fragment_tests]] fragment float4 m(uint i [[sample_mask, post_depth_coverage]]) { return i; }"},
    {"pull_model_interpolant", 'F', "struct O { float4 at [[position]]; float2 u; }; struct I { interpolant<float2, interpolation::perspective> u; };\n"
        "vertex O w(uint i [[vertex_id]]) { O o; o.at = float4(float(i & 1), float(i >> 1), 0, 1); o.u = o.at.xy; return o; } fragment float4 m(I i [[stage_in]]) { return i.u.interpolate_at_center().xyxy; }"},
    {"framebuffer_fetch", 'F', "fragment float4 m(float4 c [[color(0)]]) { return c.gbra; }"},
    {"raster_order_group", 'F', "fragment float4 m(float4 p [[position]], texture2d<float, access::read_write> t [[texture(0), raster_order_group(0)]]) { t.write(p, uint2(p.xy)); return p; }"},
    {"imageblock_fragment", 'F', "struct B { half4 a [[raster_order_group(0)]]; float b [[raster_order_group(0)]]; }; struct O { B b [[imageblock_data]]; }; fragment O m() { O o; o.b.a = 1; o.b.b = 2; return o; }"},
    {"function_stitch_visible", 'K', "[[visible]] float g(float x) { return x * 2; } kernel void m(device float *o [[buffer(0)]], visible_function_table<float(float)> t [[buffer(1)]]) { o[0] = t[0](o[0]); }"},
    {"dynamic_libraries_intersection", 'K', "using namespace raytracing; kernel void m(device float *o [[buffer(0)]], primitive_acceleration_structure s [[buffer(1)]]) { intersector<> i; o[0] = i.intersect(ray(float3(0), float3(1)), s).distance; }"},
    {"ray_query", 'K', "using namespace raytracing; kernel void m(device float *o [[buffer(0)]], instance_acceleration_structure s [[buffer(1)]]) { intersection_query<instancing> q; q.reset(ray(float3(0), float3(1)), s); o[0] = q.next(); }"},
    {"bfloat", 'K', "kernel void m(device bfloat *o [[buffer(0)]]) { o[0] = o[1] * o[2]; }"},
    {"int64", 'K', "kernel void m(device long *o [[buffer(0)]]) { o[0] = o[1] * o[2] + (o[3] >> 5); }"},
    {"packed_dot_int8", 'K', "kernel void m(device uint *o [[buffer(0)]]) { o[0] = popcount(o[1]) + clz(o[2]) + extract_bits(o[3], 3u, 5u); }"},
    {"device_coherent", 'K', "kernel void m(coherent device float *o [[buffer(0)]]) { o[0] = 1; atomic_thread_fence(mem_flags::mem_device, memory_order_seq_cst, thread_scope_device); }"},
    {"texture_coherent", 'K', "kernel void m(texture2d<float, access::read_write, memory_coherence_device> t [[texture(0)]]) { t.write(float4(1), uint2(0)); }"},
    {"logging", 'K', "#include <metal_logging>\nkernel void m(device float *o [[buffer(0)]]) { os_log_default.log(\"x\"); o[0] = 1; }"},
    {"global_constructors", 'K', "constant float c[4] = {1, 2, 3, 4}; kernel void m(device float *o [[buffer(0)]], uint i [[thread_position_in_grid]]) { o[i] = c[i & 3]; }"},
    {"argument_buffer_pointer", 'K', "struct A { device float *p; texture2d<float> t; }; kernel void m(constant A *a [[buffer(0)]], uint i [[thread_position_in_grid]]) { a[i].p[0] = a[i].t.read(uint2(0)).x; }"},
    {"argument_buffer_textures_500000", 'K', "struct A { array<texture2d<float>, 500000> t; }; kernel void m(constant A &a [[buffer(0)]], device float *o [[buffer(1)]], uint i [[thread_position_in_grid]]) { o[i] = a.t[i].read(uint2(0)).x; }"},
    {"buffer_30", 'K', "kernel void m(device float *o [[buffer(30)]]) { o[0] = 1; }"}, {"buffer_31", 'K', "kernel void m(device float *o [[buffer(31)]]) { o[0] = 1; }"},
    {"texture_127", 'K', "kernel void m(texture2d<float, access::write> t [[texture(127)]]) { t.write(1, uint2(0)); }"}, {"texture_128", 'K', "kernel void m(texture2d<float, access::write> t [[texture(128)]]) { t.write(1, uint2(0)); }"},
    {"sampler_15", 'F', "fragment float4 m(float4 p [[position]], texture2d<float> t [[texture(0)]], sampler s [[sampler(15)]]) { return t.sample(s, p.xy); }"},
    {"sampler_16", 'F', "fragment float4 m(float4 p [[position]], texture2d<float> t [[texture(0)]], sampler s [[sampler(16)]]) { return t.sample(s, p.xy); }"},
    {"threadgroup_32768", 'K', "kernel void m(device float *o [[buffer(0)]], uint i [[thread_index_in_threadgroup]]) { threadgroup float g[8192]; g[i] = i; threadgroup_barrier(mem_flags::mem_threadgroup); o[i] = g[i ^ 1]; }"},
    {"threadgroup_32784", 'K', "kernel void m(device float *o [[buffer(0)]], uint i [[thread_index_in_threadgroup]]) { threadgroup float g[8196]; g[i] = i; threadgroup_barrier(mem_flags::mem_threadgroup); o[i] = g[i ^ 1]; }"},
    {"kernel_imageblock", 'K', "struct B { half4 a; }; kernel void m(imageblock<B> b, texture2d<half, access::write> t [[texture(0)]], ushort2 p [[thread_position_in_threadgroup]], uint2 g [[thread_position_in_grid]]) { b.data(p)->a = 1; threadgroup_barrier(mem_flags::mem_threadgroup_imageblock); if (all(p == 0)) t.write(b.slice(b.data(p)->a), g); }"},
    {"tile_function", 'T', "struct B { half4 a [[color(0)]]; }; kernel void m(imageblock<B, imageblock_layout_implicit> b, ushort2 p [[thread_position_in_threadgroup]]) { B c = b.read(p); c.a = c.a.gbra; b.write(c, p); }"},
};
static bool in_child(int argc, char **argv) { return argc == 3 && !strcmp(argv[1], "from"); }

static void questions(void) {
    ASK("macos") answer("%s", text(get(get(objc_class("NSProcessInfo"), "processInfo"), "operatingSystemVersionString")));
    ASK("name") answer("%s", text(get(dev, "name")));
    ASK("architecture") if (has(dev, "architecture")) answer("%s", text(get(get(dev, "architecture"), "name"))); else answer("no query");
    static const Named FAMILY[] = {{"Apple1", 1001}, {"Apple2", 1002}, {"Apple3", 1003}, {"Apple4", 1004}, {"Apple5", 1005}, {"Apple6", 1006}, {"Apple7", 1007},
        {"Apple8", 1008}, {"Apple9", 1009}, {"Apple10", 1010}, {"Mac1", 2001}, {"Mac2", 2002}, {"Common1", 3001}, {"Common2", 3002}, {"Common3", 3003},
        {"MacCatalyst1", 4001}, {"MacCatalyst2", 4002}, {"Metal3", 5001}, {"Metal4", 5002}};
    for (int i = 0; i < N(FAMILY); i++) ASK("family.%s", FAMILY[i].name) answer(said(SEND(bool, dev, "supportsFamily:", ul), FAMILY[i].n)));
    static const Named SET[] = {{"macOS_GPUFamily1_v1", 10000}, {"macOS_GPUFamily1_v2", 10001}, {"macOS_ReadWriteTextureTier2", 10002}, {"macOS_GPUFamily1_v3", 10003},
        {"macOS_GPUFamily1_v4", 10004}, {"macOS_GPUFamily2_v1", 10005}};
    for (int i = 0; i < N(SET); i++) ASK("feature_set.%s", SET[i].name) answer(said(SEND(bool, dev, "supportsFeatureSet:", ul), SET[i].n)));
    static const char *BOOLS[] = {"isLowPower", "isHeadless", "isRemovable", "hasUnifiedMemory", "isDepth24Stencil8PixelFormatSupported", "areRasterOrderGroupsSupported",
        "supports32BitFloatFiltering", "supports32BitMSAA", "supportsQueryTextureLOD", "supportsBCTextureCompression", "supportsPullModelInterpolation",
        "areBarycentricCoordsSupported", "supportsShaderBarycentricCoordinates", "areProgrammableSamplePositionsSupported", "supportsDynamicLibraries",
        "supportsRenderDynamicLibraries", "supportsRaytracing", "supportsFunctionPointers", "supportsFunctionPointersFromRender", "supportsRaytracingFromRender",
        "supportsPrimitiveMotionBlur", "shouldMaximizeConcurrentCompilation"};
    for (int i = 0; i < N(BOOLS); i++) ASK("device.%s", BOOLS[i]) if (has(dev, BOOLS[i])) answer(said(yes(dev, BOOLS[i]))); else answer("no query");
    static const char *NUMBERS[] = {"location", "readWriteTextureSupport", "argumentBuffersSupport", "maxThreadgroupMemoryLength", "maxArgumentBufferSamplerCount",
        "maxBufferLength", "recommendedMaxWorkingSetSize", "maxTransferRate", "sparseTileSizeInBytes", "maximumConcurrentCompilationTaskCount", "peerCount",
        "queryTimestampFrequency"};
    for (int i = 0; i < N(NUMBERS); i++) ASK("device.%s", NUMBERS[i]) if (has(dev, NUMBERS[i])) answer("%lu", num(dev, NUMBERS[i])); else answer("no query");
    ASK("device.maxThreadsPerThreadgroup") { Size s = SEND(Size, dev, "maxThreadsPerThreadgroup")); answer("%lu %lu %lu", s.w, s.h, s.d); }
    static const char *METHODS[] = {"newMTL4CommandQueue", "newResidencySetWithDescriptor:error:", "newLogStateWithDescriptor:error:", "newTensorWithDescriptor:error:",
        "newIOCommandQueueWithDescriptor:error:", "newRasterizationRateMapWithDescriptor:", "newIndirectCommandBufferWithDescriptor:maxCommandCount:options:",
        "newAccelerationStructureWithDescriptor:", "newTextureViewPoolWithDescriptor:error:", "newCompilerWithDescriptor:error:", "functionHandleWithFunction:"};
    for (int i = 0; i < N(METHODS); i++) ASK("method.%s", METHODS[i]) answer(said(has(dev, METHODS[i])));
    for (ul i = 1; i <= 16; i++) ASK("samples.%lu", i) answer(said(SEND(bool, dev, "supportsTextureSampleCount:", ul), i)));
    for (ul i = 1; i <= 8; i++) ASK("vertex_amplification.%lu", i) answer(said(SEND(bool, dev, "supportsVertexAmplificationCount:", ul), i)));
    for (ul i = 1; i <= 16; i *= 2) ASK("rate_map_layers.%lu", i) answer(said(SEND(bool, dev, "supportsRasterizationRateMapWithLayerCount:", ul), i)));
    static const char *POINT[] = {"stage", "draw", "blit", "dispatch", "tile"};
    for (ul i = 0; i < 5; i++) ASK("counter_sampling.%s", POINT[i]) answer(said(SEND(bool, dev, "supportsCounterSampling:", ul), i)));
    ASK("counter_sets") {
        id s = get(dev, "counterSets"); char out[2000] = ""; int n = 0;
        for (ul i = 0; s && i < num(s, "count"); i++) {
            id c = at(s, i), all = get(c, "counters"); n += snprintf(out + n, sizeof out - n, "%s(", text(get(c, "name")));
            for (ul j = 0; j < num(all, "count"); j++) n += snprintf(out + n, sizeof out - n, "%s%s", j ? " " : "", text(get(at(all, j), "name")));
            n += snprintf(out + n, sizeof out - n, ") ");
        }
        answer("%s", n ? out : "none");
    }
    for (ul v = 0x10000; v <= 0x40000; v += 0x10000) for (ul m = 0; m < 5; m++) ASK("language.%lu.%lu", v >> 16, m) {
        id o = make("MTLCompileOptions"), e = 0; set(o, "setLanguageVersion:", v + m);
        id l = SEND(id, dev, "newLibraryWithSource:options:error:", id, id, id *), str("#include <metal_stdlib>\nkernel void k(device float *o [[buffer(0)]]) { o[0] = 1; }"), o, &e);
        result(l, e ? (long)num(e, "code") : -1);
    }
    /* What a program is told and what a pipeline says of itself */
    ASK("pipeline.kernel") {
        long c; id p = kernel_state(function(base_library(), "k"), &c); if (!p) result(p, c);
        else answer("threads %lu, simd width %lu, group memory %lu", num(p, "maxTotalThreadsPerThreadgroup"), num(p, "threadExecutionWidth"), num(p, "staticThreadgroupMemoryLength"));
    }
    ASK("program.simd") {
        id l = library("#include <metal_stdlib>\nusing namespace metal; kernel void k(device uint *o [[buffer(0)]], uint i [[thread_index_in_threadgroup]], uint a [[threads_per_simdgroup]],"
            " uint b [[simdgroups_per_threadgroup]], uint c [[quadgroups_per_threadgroup]], uint e [[dispatch_simdgroups_per_threadgroup]]) {"
            " if (i == 0) { o[0] = a; o[1] = b; o[2] = c; o[3] = 0; o[4] = e; o[5] = __METAL_VERSION__; } }", 0);
        id b = SEND(id, dev, "newBufferWithLength:options:", ul, ul), 4096, 0), c = get(queue, "commandBuffer"), e = get(c, "computeCommandEncoder");
        put(e, "setComputePipelineState:", kernel_state(function(l, "k"), 0)); SEND(void, e, "setBuffer:offset:atIndex:", id, ul, ul), b, 0, 0);
        SEND(void, e, "dispatchThreadgroups:threadsPerThreadgroup:", Size, Size), (Size){1, 1, 1}, (Size){256, 1, 1}); get(e, "endEncoding"); get(c, "commit"); get(c, "waitUntilCompleted");
        uint32_t *o = SEND(uint32_t *, b, "contents")); answer("status %lu, of 256 threads: simd width %u, simd groups %u, quad groups %u, dispatched groups %u, language %u",
            num(c, "status"), o[0], o[1], o[2], o[4], o[5]);
    }
    /* The tile that Metal chooses, for targets of 4 to 64 bytes a pixel and for samples */
    static const struct { ul format, targets, samples; int bytes; } TILE[] = {{80, 1, 1, 4}, {80, 2, 1, 8}, {115, 1, 1, 8}, {115, 2, 1, 16}, {115, 4, 1, 32}, {125, 1, 1, 16}, {125, 2, 1, 32},
        {125, 4, 1, 64}, {80, 1, 4, 4}, {115, 1, 4, 8}, {115, 2, 4, 16}, {125, 1, 4, 16}};
    for (int i = 0; i < N(TILE); i++) ASK("tile.%d_bytes_%lu_targets_%lu_samples", TILE[i].bytes, TILE[i].targets, TILE[i].samples) {
        id rp = get(objc_class("MTLRenderPassDescriptor"), "renderPassDescriptor"), c = get(queue, "commandBuffer");
        for (ul j = 0; j < TILE[i].targets; j++) {
            id d = texture_descriptor(TILE[i].samples > 1 ? 4 : 2, TILE[i].format, 256, 256, 4); set(d, "setSampleCount:", TILE[i].samples);
            id a = at(get(rp, "colorAttachments"), j); put(a, "setTexture:", with(dev, "newTextureWithDescriptor:", d)); set(a, "setLoadAction:", 2); set(a, "setStoreAction:", 1);
        }
        id e = with(c, "renderCommandEncoderWithDescriptor:", rp); if (!e) answer("no encoder"); else { answer("%lu by %lu", num(e, "tileWidth"), num(e, "tileHeight")); get(e, "endEncoding"); }
    }
    /* Limits that only a test object shows */
    for (ul i = 7; i <= 9; i++) ASK("limit.colour_targets.%lu", i) { long c; result(draw_state(colour_pipeline("x", 10, false, 1, i), &c), c); }
    for (ul i = 2; i <= 8; i++) ASK("limit.tile_bytes.%lu", i * 16) { long c; result(draw_state(colour_pipeline("x", 125, false, 1, i), &c), c); }
    static const struct { const char *name; ul type, w, h, d, n; } BIG[] = {{"1d.16384", 0, 16384, 1, 1, 1}, {"1d.16385", 0, 16385, 1, 1, 1}, {"2d.16384", 2, 16384, 16, 1, 1}, {"2d.16385", 2, 16385, 16, 1, 1},
        {"2d.32768", 2, 32768, 16, 1, 1}, {"2d.32769", 2, 32769, 16, 1, 1}, {"3d.2048", 7, 16, 16, 2048, 1}, {"3d.2049", 7, 16, 16, 2049, 1}, {"cube.16384", 5, 16384, 16384, 1, 1}, {"array.2048", 3, 16, 16, 1, 2048}, {"array.2049", 3, 16, 16, 1, 2049}};
    for (int i = 0; i < N(BIG); i++) ASK("limit.texture_%s", BIG[i].name) texture(BIG[i].type, 10, BIG[i].w, BIG[i].h, 1, 1, BIG[i].d, BIG[i].n);
    for (ul i = 1; i <= 32; i *= 2) ASK("sampler.anisotropy.%lu", i) { id d = make("MTLSamplerDescriptor"); set(d, "setMinFilter:", 1); set(d, "setMagFilter:", 1); set(d, "setMipFilter:", 2); set(d, "setMaxAnisotropy:", i); answer(said(with(dev, "newSamplerStateWithDescriptor:", d))); }
    for (ul i = 0; i <= 5; i++) ASK("sampler.address.%lu", i) { id d = make("MTLSamplerDescriptor"); set(d, "setSAddressMode:", i); set(d, "setTAddressMode:", i); answer(said(with(dev, "newSamplerStateWithDescriptor:", d))); }
    /* Programs */
    for (int i = 0; i < N(SHADER); i++) ASK("program.%s", SHADER[i].name) {
        char source[2000]; long c = 0; snprintf(source, sizeof source, "%s%s", BASE, SHADER[i].source); id l = library(source, &c);
        if (!l) { answer("not compiled, error %ld", c); break; }
        if (SHADER[i].kind == 'K') {
            id p = kernel_state(function(l, "m"), &c);
            if (p) answer("yes, threads %lu, simd width %lu", num(p, "maxTotalThreadsPerThreadgroup"), num(p, "threadExecutionWidth")); else result(p, c);
        } else if (SHADER[i].kind == 'F') { id d = colour_pipeline("x", 80, false, 1, 1); put(d, "setFragmentFunction:", function(l, "m")); id w = function(l, "w"); if (w) put(d, "setVertexFunction:", w); result(draw_state(d, &c), c); }
        else {
            id d = make("MTLTileRenderPipelineDescriptor"), e = 0; put(d, "setTileFunction:", function(l, "m")); set(at(get(d, "colorAttachments"), 0), "setPixelFormat:", 80); set(d, "setRasterSampleCount:", 1);
            id p = SEND(id, dev, "newRenderPipelineStateWithTileDescriptor:options:reflection:error:", id, ul, id, id *), d, 0, 0, &e);
            if (p) answer("yes, threads %lu, sample length %lu", num(p, "maxTotalThreadsPerThreadgroup"), num(p, "imageblockSampleLength")); else result(p, e ? (long)num(e, "code") : -1);
        }
    }
    ASK("program.mesh") {
        long c; char source[2000]; snprintf(source, sizeof source, "%s%s", BASE, "struct P { float4 at [[position]]; }; [[mesh]] void m(mesh<P, void, 3, 1, topology::triangle> o) { o.set_primitive_count(1);"
            " for (uint i = 0; i < 3; i++) { P p; p.at = float4(i & 1, i >> 1, 0, 1); o.set_vertex(i, p); o.set_index(i, i); } }"); id l = library(source, &c), e = 0;
        if (!l) answer("not compiled, error %ld", c); else {
            id d = make("MTLMeshRenderPipelineDescriptor"); put(d, "setMeshFunction:", function(l, "m")); put(d, "setFragmentFunction:", function(l, "f")); set(at(get(d, "colorAttachments"), 0), "setPixelFormat:", 80);
            id p = SEND(id, dev, "newRenderPipelineStateWithMeshDescriptor:options:reflection:error:", id, ul, id, id *), d, 0, 0, &e); result(p, e ? (long)num(e, "code") : -1); }
    }
    /* Formats: a texture for each use, a pipeline that draws, blends and has 4 samples, the size in a heap, the row of a picture in a buffer */
    for (int i = 0; i < N(FORMAT); i++) {
        const char *n = FORMAT[i].name; ul f = FORMAT[i].n; bool depth = f >= 250 && f <= 262;
        ASK("format.%s.texture", n) texture(2, f, 240, 240, 1, 1, 1, 1);
        ASK("format.%s.texture_3d", n) texture(7, f, 48, 48, 1, 1, 4, 1);
        ASK("format.%s.texture_write", n) texture(2, f, 240, 240, 3, 1, 1, 1);
        ASK("format.%s.texture_target", n) texture(2, f, 240, 240, 5, 1, 1, 1);
        ASK("format.%s.texture_4_samples", n) texture(4, f, 240, 240, 5, 4, 1, 1);
        ASK("format.%s.heap", n) { SizeAlign s = SEND(SizeAlign, dev, "heapTextureSizeAndAlignWithDescriptor:", id), texture_descriptor(2, f, 240, 240, 1)); answer("%lu, align %lu", s.size, s.align); }
        ASK("format.%s.heap_target", n) { SizeAlign s = SEND(SizeAlign, dev, "heapTextureSizeAndAlignWithDescriptor:", id), texture_descriptor(2, f, 240, 240, 5)); answer("%lu, align %lu", s.size, s.align); }
        ASK("format.%s.row_align", n) answer("%lu", SEND(ul, dev, "minimumLinearTextureAlignmentForPixelFormat:", ul), f));
        ASK("format.%s.sparse_tile", n) { Size s = SEND(Size, dev, "sparseTileSizeWithTextureType:pixelFormat:sampleCount:", ul, ul, ul), 2, f, 1); answer("%lu by %lu", s.w, s.h); }
        if (f >= 130 && f <= 241) continue;
        ASK("format.%s.draw", n) { long c; id d = colour_pipeline(n, depth ? 80 : f, false, 1, 1); if (depth) set(d, f == 253 || f == 261 || f == 262 ? "setStencilAttachmentPixelFormat:" : "setDepthAttachmentPixelFormat:", f); result(draw_state(d, &c), c); }
        if (depth) continue;
        ASK("format.%s.blend", n) { long c; result(draw_state(colour_pipeline(n, f, true, 1, 1), &c), c); }
        ASK("format.%s.draw_4_samples", n) { long c; result(draw_state(colour_pipeline(n, f, false, 4, 1), &c), c); }
    }
}
int main(int argc, char **argv) {
    if (in_child(argc, argv)) { from = atoi(argv[2]); metal_open(); questions(); if (open_item) pool_close(pool); printf("@end\n"); return 0; }
    for (int next = 0, done = 0; !done;) {
        char cmd[1200], line[4000], last[200] = "?"; int before = next; bool answered = true;
        snprintf(cmd, sizeof cmd, "'%s' from %d 2>/dev/null", argv[0], next); FILE *p = popen(cmd, "r"); if (!p) return 1;
        while (fgets(line, sizeof line, p)) {
            if (!strncmp(line, "@end", 4)) done = 1;
            else if (*line == '@') { char *t = strchr(line, '\t'); if (!answered) printf("%s\tno answer\n", last); next = atoi(line + 1); snprintf(last, sizeof last, "%s", t + 1); last[strcspn(last, "\n")] = 0; answered = false; }
            else { fputs(line, stdout); answered = true; }
        }
        int code = pclose(p); if (!done && !answered) printf("%s\tabort\n", last); fflush(stdout);
        if (!done && next == before) { fprintf(stderr, "no progress at question %d, code %d\n", next, code); return 1; }
    }
    return 0;
}
