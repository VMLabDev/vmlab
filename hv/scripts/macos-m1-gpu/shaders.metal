// shaders.metal (card #3630): the shaders of pictures.c, our own. Metal translates them at run time, so no shader tool is needed.
// JITTER is 0 for a picture. When times are taken it is another small number in each process, so that no cache has the program.
#include <metal_stdlib>
using namespace metal;
constexpr sampler near(filter::nearest, address::clamp_to_edge);
constexpr sampler lin(filter::linear, address::clamp_to_edge);
struct V { float4 at [[position]]; float2 uv; };
struct R { float4 at [[position]]; float2 uv; float2 size; uint n [[flat]]; };
static float2 corner(uint i) { return float2(i & 1, i >> 1); }
vertex V v_full(uint i [[vertex_id]]) { float2 c = corner(i); return { float4(c * 2 - 1, 0, 1), float2(c.x, 1 - c.y) + float(JITTER) }; }
// Rectangles in pixels, one an instance: x, y, width, height. k[0] is the size of the target
vertex R v_rect(uint i [[vertex_id]], uint n [[instance_id]], constant float2 &size [[buffer(0)]], constant float4 *r [[buffer(1)]]) {
  float2 c = corner(i), p = r[n].xy + c * r[n].zw; return { float4(p.x / size.x * 2 - 1, 1 - p.y / size.y * 2, 0, 1), c + float(JITTER), r[n].zw, n };
}
// Many small triangles, placed by whole numbers
vertex R v_many(uint i [[vertex_id]], constant float2 &size [[buffer(0)]]) {
  uint t = i / 3, k = i % 3; uint2 at = uint2(t * 37 % 251, t * 101 % 241); float2 p = float2(at) / float2(251, 241) * size + float2(k == 1 ? 9 : 0, k == 2 ? 7 : 0);
  return { float4(p.x / size.x * 2 - 1, 1 - p.y / size.y * 2, float(t % 97) / 97, 1), float2(k & 1, k >> 1), size, t };
}
static half4 wheel(uint n) { return half4(half(n * 5 % 16) / 16, half(n * 3 % 16) / 16, half(n * 7 % 16) / 16, 1); }
static half4 scene(uint2 p) { half4 c = half4(half((p.x * 5 + p.y * 3) & 63) / 64, ((p.x >> 3) ^ (p.y >> 3)) & 1 ? 0.875h : 0.25h, half(p.y & 31) / 32, 1); return ((p.x >> 4) + (p.y >> 4)) % 5 == 0 ? c * 0.5h : c; }
fragment half4 f_scene(V v [[stage_in]]) { return scene(uint2(v.at.xy)); }
fragment float4 f_wide(V v [[stage_in]]) { half4 c = scene(uint2(v.at.xy)); return float4(c.r * 1.25h, c.g - 0.125h, c.b, c.a); }
fragment float4 f_depth(R v [[stage_in]]) { return float4(wheel(v.n)); }
fragment half4 f_read(V v [[stage_in]], texture2d<half> t [[texture(0)]]) { return t.read(uint2(v.at.xy)); }
fragment float4 f_near(V v [[stage_in]], texture2d<float> t [[texture(0)]]) { return t.sample(near, v.uv); }
fragment float4 f_fourth(V v [[stage_in]], texture2d<float> t [[texture(0)]]) { return t.read(uint2(v.at.xy) * 4 + 1); }
fragment float4 f_lin(V v [[stage_in]], texture2d<float> t [[texture(0)]]) { return t.sample(lin, v.uv); }
fragment float4 f_stretch(V v [[stage_in]], texture2d<float> t [[texture(0)]]) { return t.sample(lin, v.uv * 0.71 + 0.13); }

// Blur: a level from the one before, by 13 reads whose outer ones lie past the edge, and back by a tent of 9
static half4 down(texture2d<half> t, sampler s, float2 uv, float2 d) {
  half4 c = t.sample(s, uv, level(0)) * 0.125h;
  for (int y = -1; y <= 1; y += 2) for (int x = -1; x <= 1; x += 2) c += t.sample(s, uv + d * float2(x, y), level(0)) * 0.125h + t.sample(s, uv + d * 2 * float2(x, y), level(0)) * 0.03125h;
  for (int k = -1; k <= 1; k += 2) c += (t.sample(s, uv + d * float2(2 * k, 0), level(0)) + t.sample(s, uv + d * float2(0, 2 * k), level(0))) * 0.0625h;
  return c;
}
static half4 up(texture2d<half> t, sampler s, float2 uv, float2 d) {
  half4 c = 0; for (int y = -1; y <= 1; y++) for (int x = -1; x <= 1; x++) c += t.sample(s, uv + d * float2(x, y), level(0)) * (half(2 - abs(x)) * half(2 - abs(y)) / 16.0h); return c;
}
fragment half4 f_down(V v [[stage_in]], texture2d<half> t [[texture(0)]]) { return down(t, lin, v.uv, 1.0 / float2(t.get_width(), t.get_height())); }
fragment half4 f_up(V v [[stage_in]], texture2d<half> t [[texture(0)]]) { return up(t, lin, v.uv, 1.0 / float2(t.get_width(), t.get_height())); }
kernel void k_down(texture2d<half> t [[texture(0)]], texture2d<half, access::write> o [[texture(1)]], uint2 p [[thread_position_in_grid]]) {
  float2 n = float2(o.get_width(), o.get_height()); if (all(float2(p) < n)) o.write(down(t, lin, (float2(p) + 0.5) / n + float(JITTER), 1.0 / float2(t.get_width(), t.get_height())), p);
}
kernel void k_up(texture2d<half> t [[texture(0)]], texture2d<half, access::write> o [[texture(1)]], uint2 p [[thread_position_in_grid]]) {
  float2 n = float2(o.get_width(), o.get_height()); if (all(float2(p) < n)) o.write(up(t, lin, (float2(p) + 0.5) / n + float(JITTER), 1.0 / float2(t.get_width(), t.get_height())), p);
}
// One level of a texture that has all of them: k.x is the level, k.y and k.z the start and the step of the place
fragment float4 f_level(V v [[stage_in]], texture2d<float> t [[texture(0)]], sampler s [[sampler(0)]], constant float4 &k [[buffer(0)]]) { return t.sample(s, v.uv * k.z + k.y, level(k.x)); }
fragment float4 f_auto(V v [[stage_in]], texture2d<float> t [[texture(0)]], sampler s [[sampler(0)]], constant float4 &k [[buffer(0)]]) { return t.sample(s, float2(v.uv.x * k.z + v.uv.y * k.w, v.uv.y * k.z) + k.y); }
fragment float4 f_bicubic(V v [[stage_in]], texture2d<float> t [[texture(0)]], constant float4 &k [[buffer(0)]]) { constexpr sampler s(filter::bicubic, address::clamp_to_edge); return t.sample(s, v.uv * k.z + k.y); }
constexpr sampler cubic(filter::bicubic, address::clamp_to_edge);
fragment float4 f_cubic_level(V v [[stage_in]], texture2d<float> t [[texture(0)]]) { return t.sample(cubic, v.uv * 1.3 - 0.15, level(v.uv.x * 3)); }
fragment float4 f_cubic_array(V v [[stage_in]], texture2d_array<float> t [[texture(0)]]) { return t.sample(cubic, v.uv * 1.3 - 0.15, uint(v.at.x) / 16 % 4); }
fragment float4 f_cubic_choice(V v [[stage_in]], texture2d<float> t [[texture(0)]], texture2d_array<float> u [[texture(1)]]) { return (uint(v.at.y) / 8 & 1) ? t.sample(cubic, v.uv) : u.sample(cubic, v.uv, 2); }
kernel void k_cubic(texture2d<float> t [[texture(0)]], texture2d<float, access::write> o [[texture(1)]], uint2 p [[thread_position_in_grid]]) { o.write(t.sample(cubic, (float2(p) + 0.5) / float2(o.get_width(), o.get_height()) * 1.3 - 0.15, level(0)), p); }
fragment float4 f_pixels(V v [[stage_in]], texture2d<float> t [[texture(0)]], constant float4 &k [[buffer(0)]]) { constexpr sampler s(filter::linear, address::clamp_to_edge, coord::pixel); return t.sample(s, v.at.xy * k.z + k.y); }
fragment float4 f_gather(V v [[stage_in]], texture2d<float> t [[texture(0)]]) { return t.gather(lin, v.uv, int2(1, -1), component::y); }

// Layers, masks, soft and bent edges
static half4 glaze(R v) { half a = half(v.n % 4 + 1) / 4 * (v.uv.y < 0.503 ? 1.0h : 0.5h); return half4(wheel(v.n + 1).rgb, 1) * a; } // no row of these rectangles has its middle at 0.503
fragment half4 f_layer(R v [[stage_in]]) { return glaze(v); }
static float box(float2 p, float2 b, float r) { float2 q = abs(p) - b + r; return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r; }
fragment half4 f_round(R v [[stage_in]]) { half a = half(saturate(0.5 - box((v.uv - 0.5) * v.size, v.size * 0.5 - 1, 11))); return half4(wheel(v.n + 2).rgb, 1) * a * 0.75h; }
fragment half4 f_soft(R v [[stage_in]]) { return half4(0, 0, 0, 0.625h * half(1 - smoothstep(-6.0, 6.0, box((v.uv - 0.5) * v.size, v.size * 0.5 - 8, 14)))); }
// Glass: near the edge of a rounded box the picture behind is read far from the pixel, along the normal, one place for each colour
fragment half4 f_glass(R v [[stage_in]], texture2d<half> sharp [[texture(0)]], texture2d<half> soft [[texture(1)]], constant float2 &size [[buffer(0)]]) {
  float2 p = (v.uv - 0.5) * v.size, b = v.size * 0.5 - 1; float d = box(p, b, 20);
  float2 n = float2(box(p + float2(1, 0), b, 20) - box(p - float2(1, 0), b, 20), box(p + float2(0, 1), b, 20) - box(p - float2(0, 1), b, 20)) * 0.5;
  float bend = saturate(1 + d / 16); bend = bend * bend * 48; float2 at = v.at.xy / size; half3 c;
  for (int k = 0; k < 3; k++) c[k] = soft.sample(lin, at + n * bend * (1 + 0.125 * k) / size)[k];
  half edge = half(saturate(1.5 - abs(d + 1.5))); c = mix(c, sharp.sample(lin, at - n * bend / size).rgb, 0.25h) + edge * half(max(0.0, dot(n, float2(-0.6, -0.8)))) * 0.5h;
  half a = half(saturate(0.5 - d)); return half4(c * a, a);
}

// The tile: reads of the target, a target that is not stored, a function over the tile
fragment half4 f_fetch(R v [[stage_in]], half4 d [[color(0)]]) { half4 c = wheel(v.n + 3); return half4(mix(d.gbr, c.rgb, 0.25h), 1); }
struct Two { half4 a [[color(0)]]; half4 b [[color(1)]]; };
fragment Two f_side(R v [[stage_in]], Two d) { half4 c = glaze(v); Two o; o.a = d.a; o.b = c + d.b * (1 - c.a); return o; }
fragment half4 f_join(V v [[stage_in]], Two d) { return d.b + d.a * (1 - d.b.a); }
struct Pixel { half4 a [[color(0)]]; };
kernel void t_swap(imageblock<Pixel, imageblock_layout_implicit> b, ushort2 p [[thread_position_in_threadgroup]]) { Pixel c = b.read(p); c.a = half4(c.a.gbr * 0.75h, c.a.a); b.write(c, p); }
kernel void t_save(imageblock<Pixel, imageblock_layout_implicit> b, texture2d<half, access::write> o [[texture(0)]], ushort2 p [[thread_position_in_threadgroup]], uint2 g [[thread_position_in_grid]]) { o.write(b.read(p).a, g); }

// Blocks: a group fills a block of pixels in the memory of a tile, and one thread writes it into the picture
struct Cell { half4 c; };
struct CellR { float c; };
kernel void k_block(texture2d<half, access::write> o [[texture(0)]], imageblock<Cell> b, uint2 p [[thread_position_in_grid]], ushort2 l [[thread_position_in_threadgroup]]) {
  threadgroup_imageblock Cell *d = b.data(l); d->c = scene(p) + half(JITTER); threadgroup_barrier(mem_flags::mem_threadgroup_imageblock); if (all(l == 0)) o.write(b.slice(d->c), p);
}
kernel void k_block_float(texture2d<float, access::write> o [[texture(0)]], imageblock<CellR> b, uint2 p [[thread_position_in_grid]], ushort2 l [[thread_position_in_threadgroup]]) {
  threadgroup_imageblock CellR *d = b.data(l); d->c = float(p.x) + float(p.y) / 1024; threadgroup_barrier(mem_flags::mem_threadgroup_imageblock); if (all(l == 0)) o.write(b.slice(d->c), p);
}
// A blur over a block: the group reads its block of the source, works in the tile, and writes the block
kernel void k_block_blur(texture2d<half> t [[texture(0)]], texture2d<half, access::write> o [[texture(1)]], imageblock<Cell> b, uint2 p [[thread_position_in_grid]], ushort2 l [[thread_position_in_threadgroup]], ushort2 n [[threads_per_threadgroup]]) {
  float2 size = float2(o.get_width(), o.get_height()); half4 c = 0;
  for (int i = -4; i <= 4; i++) c += t.sample(lin, (float2(p) + 0.5 + float2(i * 1.5, i)) / size, level(0)) * (half(5 - abs(i)) / 25.0h);
  threadgroup_imageblock Cell *d = b.data(l); d->c = c; threadgroup_barrier(mem_flags::mem_threadgroup_imageblock); if (all(l == 0)) o.write(b.slice(d->c), p);
}
kernel void k_scene(texture2d<half, access::write> o [[texture(0)]], uint2 p [[thread_position_in_grid]]) { if (p.x < o.get_width() && p.y < o.get_height()) o.write(scene(p) + half(JITTER), p); }
kernel void k_add(texture2d<float, access::read_write> t [[texture(0)]], uint2 p [[thread_position_in_grid]]) { if (p.x < t.get_width() && p.y < t.get_height()) t.write(t.read(p) * 0.5 + 0.25, p); }

// A part of a picture, at a place of its own; and a rounded shape that writes no colour but the stencil
kernel void k_patch(texture2d<half, access::write> o [[texture(0)]], constant uint2 &at [[buffer(0)]], uint2 p [[thread_position_in_grid]]) { if (all(p + at < uint2(o.get_width(), o.get_height()))) o.write(wheel(p.x / 7 + p.y / 5), p + at); }
fragment half4 f_clip(R v [[stage_in]]) { if (box((v.uv - 0.5) * v.size, v.size * 0.5, 23.3) > 0) discard_fragment(); return 0; }

// Textures and samplers by an index out of a buffer: the same for the draw, for each pixel, and out of a texel
struct Bag { array<texture2d<float>, 8> t; array<sampler, 4> s; };
fragment float4 f_bag(V v [[stage_in]], constant Bag &b [[buffer(1)]], constant uint *index [[buffer(2)]]) { uint n = uint(v.at.x) / 9 + uint(v.at.y) / 7 * 3; return b.t[index[n % 16]].sample(b.s[index[n % 16 + 16]], v.uv * 1.5 - 0.25, level(0)); }
fragment float4 f_bag_one(V v [[stage_in]], constant Bag &b [[buffer(1)]], constant uint *index [[buffer(2)]]) { return b.t[index[3]].sample(b.s[index[19]], v.uv * 1.5 - 0.25); }
fragment float4 f_bag_texel(V v [[stage_in]], texture2d<float> names [[texture(0)]], constant Bag &b [[buffer(1)]]) { uint n = uint(names.read(uint2(v.at.xy) / 8).r * 255 + 0.5); return b.t[n & 7].sample(b.s[n >> 3 & 3], v.uv * 1.5 - 0.25, level(0)); }
kernel void k_bag(texture2d<float, access::write> o [[texture(0)]], constant Bag &b [[buffer(1)]], constant uint *index [[buffer(2)]], uint2 p [[thread_position_in_grid]]) {
  uint n = p.x / 9 + p.y / 7 * 3; o.write(b.t[index[n % 16]].sample(b.s[index[n % 16 + 16]], (float2(p) + 0.5) / 64 * 1.5 - 0.25, level(0)), p);
}
fragment half4 f_planes(V v [[stage_in]], texture2d<half> y [[texture(0)]], texture2d<half> c [[texture(1)]]) {
  half l = (y.sample(lin, v.uv).r - 0.0625h) * 1.164h; half2 k = c.sample(lin, v.uv).rg - 0.5h; return half4(saturate(half3(l + 1.793h * k.y, l - 0.213h * k.x - 0.533h * k.y, l + 2.112h * k.x)), 1);
}

// Numbers: each pixel is another operand
static uint hash(uint2 p) { uint h = p.x * 374761393u + p.y * 668265263u; h = (h ^ (h >> 13)) * 1274126177u; return h ^ (h >> 16); }
kernel void n_int(texture2d<uint, access::write> o [[texture(0)]], uint2 p [[thread_position_in_grid]]) {
  uint a = hash(p), b = hash(p + 77), k = b & 31; uint4 r = uint4(a * b, a / (b >> 7 | 1), int(a) >> k, mulhi(a, b)); r ^= uint4(rotate(a, k), popcount(a) + clz(b >> 9) + ctz(a | 256), extract_bits(a, k & 15, 9u), insert_bits(a, b, k & 15, 7u));
  r += uint4(uint(int(a) % int(b >> 9 | 1)), absdiff(a, b), addsat(a, b), uint(max(int(a), int(b)))); o.write(r, p);
}
kernel void n_long(texture2d<uint, access::write> o [[texture(0)]], uint2 p [[thread_position_in_grid]]) {
  ulong a = ulong(hash(p)) << 32 | hash(p + 5), b = ulong(hash(p + 9)) << 13 | hash(p + 11); ulong c = a * b + (a >> (b & 63)), d = as_type<ulong>(long(a) >> (b & 31)) - b; o.write(uint4(uint(c), uint(c >> 32), uint(d), uint(d >> 32)), p);
}
kernel void n_float(texture2d<float, access::write> o [[texture(0)]], uint2 p [[thread_position_in_grid]]) {
  float a = float(int(hash(p) >> 8)) / 65536 - 128, b = float(hash(p + 3) >> 12) / 4096 + 0.001; o.write(float4(fma(a, b, -3.25f), rint(a) + floor(b) * 0.5 + trunc(a * 0.1f), fmin(a, b) * fract(b), float(half(a)) + float(int(a))), p);
}
kernel void n_half(texture2d<half, access::write> o [[texture(0)]], uint2 p [[thread_position_in_grid]]) {
  half a = half(int(hash(p) & 0xffff)) / 512 - 64, b = half(hash(p + 3) & 1023) / 256 + 0.01h; o.write(half4(a * b, a + b * 0.125h, fma(a, b, 1.5h), clamp(a, -b, b)), p);
}
kernel void n_curves(texture2d<float, access::write> o [[texture(0)]], uint2 p [[thread_position_in_grid]]) { float a = float(hash(p) >> 8) / 16777216 * 6 + 0.01; o.write(float4(sin(a), exp2(a * 0.5) / 8, log2(a), pow(a / 6, 2.2f)), p); }
kernel void n_divide(texture2d<float, access::write> o [[texture(0)]], uint2 p [[thread_position_in_grid]]) { float a = float(hash(p) >> 8) / 16777216 * 6 + 0.01, b = float(hash(p + 1) >> 8) / 16777216 + 0.5; o.write(float4(a / b, sqrt(a), rsqrt(a) / 4, fmod(a, b)), p); }
kernel void n_pack(texture2d<uint, access::write> o [[texture(0)]], uint2 p [[thread_position_in_grid]]) {
  float4 c = float4(hash(p) >> 8, hash(p + 1) >> 8, hash(p + 2) >> 8, hash(p + 3) >> 8) / 16777216; o.write(uint4(pack_float_to_unorm4x8(c), pack_float_to_srgb_unorm4x8(c), pack_float_to_unorm10a2(c), as_type<uint>(half2(c.xy * 40 - 20))), p);
}
// A group that shares its memory, the words of a SIMD group, and a count by all threads
kernel void n_group(texture2d<uint, access::write> o [[texture(0)]], device atomic_uint *all [[buffer(0)]], uint2 p [[thread_position_in_grid]], uint l [[thread_index_in_threadgroup]], threadgroup atomic_uint *g [[threadgroup(0)]], uint s [[thread_index_in_simdgroup]]) {
  if (l < 8) atomic_store_explicit(&g[l], 0, memory_order_relaxed); threadgroup_barrier(mem_flags::mem_threadgroup); atomic_fetch_add_explicit(&g[l & 7], hash(p) & 255, memory_order_relaxed);
  uint m = simd_sum(hash(p) & 1023), x = simd_prefix_inclusive_sum(s), q = quad_max(l); threadgroup_barrier(mem_flags::mem_threadgroup); atomic_fetch_add_explicit(all, 1, memory_order_relaxed);
  o.write(uint4(atomic_load_explicit(&g[l & 7], memory_order_relaxed), m, x, q), p);
}
kernel void k_heavy(texture2d<float, access::write> o [[texture(0)]], uint2 p [[thread_position_in_grid]]) { float a = float(p.x) * 0.001 + float(JITTER), b = float(p.y) * 0.001; for (int i = 0; i < 256; i++) { a = fma(a, 0.999f, b * 0.01f); b = fma(b, 1.001f, a * -0.01f); } o.write(float4(a, b, 0, 1), p); }
