// Test pictures of our own, drawn by Metal and by Core Animation into textures of our own, the same on a real M1 Mac and
// in the emulated one (card #3027). No window server and no login is needed, and nothing is installed.
//
//   osascript -l JavaScript pictures.js OUT [SCENE...]     a SCENE may end in * ; with none, all scenes
//
// macOS ignores all GPU work of a process after a few failed commands, so the program ends at a scene that the GPU failed and
// prints "more": run it again with the same OUT, and it goes on with the scenes that OUT does not have.
//
// OUT gets one file NAME.raw a scene (rows from the top, no padding) and index.jsonl, a line each: the size, the format,
// the row length, or the error. macos-m1-pictures.py compares two such folders. The scenes ca_* hold text in a font of the
// system: their files stay on the machine that is allowed to hold them (C2).
ObjC.import("Foundation"); ObjC.import("Metal"); ObjC.import("QuartzCore"); ObjC.import("IOSurface"); ObjC.import("CoreGraphics");
ObjC.bindFunction("MTLCreateSystemDefaultDevice", ["id", []]);
// The bridge cannot read the signature of beginFrameAtTime:timeStamp:, so that one call goes to the runtime as it is
ObjC.bindFunction("sel_registerName", ["void *", ["char *"]]); ObjC.bindFunction("objc_msgSend", ["void", ["id", "void *", "double", "void *"]]);

const F = { a8: 1, r8: 10, r16f: 25, rg8: 30, rg16f: 65, rgba8: 70, rgba8s: 71, bgra8: 80, bgra8s: 81, rgb10a2: 90, rg11b10f: 92,
  bgr10a2: 94, rgba16: 110, rgba16f: 115, rgba32f: 125, bgra10xr: 552, bgr10xr: 554, yuv8: 500, yuv10: 505 };
const BYTES = { a8: 1, r8: 1, r16f: 2, rg8: 2, rg16f: 4, rgba16: 8, rgba16f: 8, rgba32f: 16, bgra10xr: 8 };
const bpp = f => BYTES[f] || 4;

const MSL = `
#include <metal_stdlib>
using namespace metal;
struct V { float4 at [[position]]; float2 uv; };
static V corner(uint i, float s) {
  float2 c = float2(i & 1, i >> 1); V v; v.at = float4((c * 2 - 1) * s, 0, 1); v.uv = float2(c.x, 1 - c.y); return v;
}
vertex V v_full(uint i [[vertex_id]]) { return corner(i, 1); }
vertex V v_inset(uint i [[vertex_id]]) { return corner(i, 0.75); }
vertex V v_half(uint i [[vertex_id]]) { V v = corner(i, 0.5); v.at.x += 0.25; return v; }
constexpr sampler near(filter::nearest, address::clamp_to_edge);
constexpr sampler lin(filter::linear, address::clamp_to_edge);
static half4 quads(float2 uv) {
  if (uv.y < 0.5) return uv.x < 0.5 ? half4(0.83h, 0.21h, 0.09h, 1) : half4(0.12h, 0.71h, 0.27h, 1);
  return uv.x < 0.5 ? half4(0.07h, 0.18h, 0.88h, 1) : half4(0.61h, 0.42h, 0.13h, 0.66h);
}
fragment half4 f_quads(V v [[stage_in]]) { return quads(v.uv); }
fragment float4 f_wide(V v [[stage_in]]) { half4 q = quads(v.uv); return float4(q.r * 1.4h, q.g - 0.2h, q.b * 1.2h, q.a); }
fragment half4 f_ramp(V v [[stage_in]]) { return half4(v.uv.x, v.uv.y, 1 - v.uv.x, 1); }
fragment half4 f_over(V v [[stage_in]]) { half a = v.uv.x < 0.5 ? 0.4h : 0.75h; return half4(0.9h, 0.3h, 0.55h, 1) * a; }
fragment half4 f_near(V v [[stage_in]], texture2d<half> t [[texture(0)]]) { return t.sample(near, v.uv); }
fragment half4 f_lin(V v [[stage_in]], texture2d<half> t [[texture(0)]]) { return t.sample(lin, v.uv); }
fragment float4 f_read(V v [[stage_in]], texture2d<float> t [[texture(0)]]) { return t.read(uint2(v.at.xy)); }
fragment half4 f_fetch(V v [[stage_in]], half4 d [[color(0)]]) { return half4(d.b, d.r, d.g * 0.5h, d.a); }
fragment half4 f_save(V v [[stage_in]], half4 d [[color(0)]], texture2d<half, access::write> o [[texture(0), raster_order_group(0)]]) { o.write(d, uint2(v.at.xy)); return d; }
fragment half4 f_put(V v [[stage_in]], half4 d [[color(0)]], texture2d<half, access::read> t [[texture(0), raster_order_group(0)]]) { return t.read(uint2(v.at.xy)) * 0.75h + d * 0.25h; }
fragment half4 f_save_apart(V v [[stage_in]], half4 d [[color(0)]], texture2d<half, access::write> o [[texture(0)]]) { o.write(d, uint2(v.at.xy)); return d; }
fragment half4 f_put_apart(V v [[stage_in]], half4 d [[color(0)]], texture2d<half, access::read> t [[texture(0)]]) { return t.read(uint2(v.at.xy)) * 0.75h + d * 0.25h; }
fragment half4 f_save_vary(V v [[stage_in]], texture2d<float, access::write> o [[texture(0)]]) { o.write(float4(v.uv, 0.25, 1), uint2(v.at.xy)); return 1; }
fragment half4 f_save_part(V v [[stage_in]], half4 d [[color(0)]], texture2d<half, access::write> o [[texture(0)]]) { o.write(half4(d.bgr, d.a * 0.5h), uint2(v.at.xy)); return d; }
struct Two { half4 a [[color(0)]]; half4 b [[color(1)]]; };
struct Second { half4 b [[color(1)]]; };
fragment Second f_layer(V v [[stage_in]]) { Second o; o.b = half4(0.8h, 0.35h, 0.15h, 1) * half(0.25 + 0.5 * v.uv.x); return o; }
fragment half4 f_compose(V v [[stage_in]], Two t) { return t.b + t.a * (1 - t.b.a); }
static half4 blur(texture2d<half> t, float2 uv, float2 d) {
  return t.sample(lin, uv) * 0.227h + (t.sample(lin, uv + d * 1.385) + t.sample(lin, uv - d * 1.385)) * 0.3162h
    + (t.sample(lin, uv + d * 3.231) + t.sample(lin, uv - d * 3.231)) * 0.0703h;
}
fragment half4 f_blurx(V v [[stage_in]], texture2d<half> t [[texture(0)]]) { return blur(t, v.uv, float2(1.0 / t.get_width(), 0)); }
fragment half4 f_blury(V v [[stage_in]], texture2d<half> t [[texture(0)]]) { return blur(t, v.uv, float2(0, 1.0 / t.get_height())); }
fragment half4 f_quad(V v [[stage_in]]) {
  half2 s = half2(floor(v.at.xy)) / 64.0h;
  s += quad_shuffle_xor(s, 2); s += quad_shuffle_xor(s, 1); return half4(s * 0.25h, 0, 1);
}
fragment float4 f_slope(V v [[stage_in]]) { float2 p = v.uv * v.uv; return float4(dfdx(p.x) * 16, dfdy(p.y) * 16, fwidth(p.x + p.y) * 8, 1); }
fragment half4 f_yuv(V v [[stage_in]], texture2d<half> y [[texture(0)]], texture2d<half> c [[texture(1)]]) {
  half l = (y.sample(lin, v.uv).r - 0.0627h) * 1.164h; half2 k = c.sample(lin, v.uv).rg - 0.502h;
  return half4(saturate(half3(l + 1.793h * k.y, l - 0.213h * k.x - 0.533h * k.y, l + 2.112h * k.x)), 1);
}
fragment half4 f_luma(V v [[stage_in]]) { return half4(0.1h + 0.75h * half(v.uv.x), 0, 0, 1); }
fragment half4 f_chroma(V v [[stage_in]]) { return half4(v.uv.x < 0.5 ? 0.3h : 0.65h, v.uv.y < 0.5 ? 0.7h : 0.4h, 0, 1); }
fragment half4 f_mask(V v [[stage_in]], texture2d<half> t [[texture(0)]], constant float4 &c [[buffer(0)]]) { return half4(c) * t.sample(near, v.uv).r; }
fragment half4 f_maska(V v [[stage_in]], texture2d<half> t [[texture(0)]], constant float4 &c [[buffer(0)]]) { return half4(c) * t.sample(near, v.uv).a; }
fragment half4 f_matrix(V v [[stage_in]], texture2d<half> t [[texture(0)]], constant float4 *m [[buffer(0)]]) {
  half4 p = t.sample(near, v.uv); half3 c = p.rgb / max(p.a, 0.001h);
  c = half3(m[0].rgb) * c.r + half3(m[1].rgb) * c.g + half3(m[2].rgb) * c.b + half3(m[3].rgb); return half4(clamp(c, 0.0h, 1.0h) * p.a, p.a);
}
fragment float4 f_curve(V v [[stage_in]]) {
  float3 c = float3(v.uv.x, v.uv.y, 1 - v.uv.x);
  float3 l = select(pow((c + 0.055) / 1.055, 2.4), c / 12.92, c <= 0.04045);
  return float4(v.uv.y < 0.5 ? l : pow(c, float3(1 / 2.2)), 1);
}
fragment half4 f_radial(V v [[stage_in]]) { half d = half(length(v.uv - 0.5) * 2); return mix(half4(1, 0.8h, 0.2h, 1), half4(0.1h, 0.1h, 0.5h, 1), saturate(d)); }
static float box(float2 p, float2 b, float r) { float2 q = abs(p) - b + r; return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r; }
fragment half4 f_round(V v [[stage_in]]) { half a = half(saturate(0.5 - box(v.uv * 64 - 32, float2(24, 18), 9))); return half4(0.2h, 0.5h, 0.9h, 1) * a; }
fragment half4 f_shadow(V v [[stage_in]]) { float d = max(box(v.uv * 64 - 32, float2(20, 14), 6), 0.0); half a = half(0.6 * exp(-d * d / 50)); return half4(0, 0, 0, a); }
fragment float4 f_gamut(V v [[stage_in]]) {
  float3 p = float3(quads(v.uv).rgb);
  return float4(1.2249 * p.r - 0.2247 * p.g, -0.0420 * p.r + 1.0419 * p.g, -0.0196 * p.r - 0.0786 * p.g + 1.0979 * p.b, 1);
}
static half4 wave(uint2 p) { return half4(half(p.x) / 64.0h, half(p.y) / 64.0h, half((p.x * 3 + p.y * 5) % 64) / 64.0h, 1); }
// The ways a colour of a vertex reaches a pixel. The colours are in a buffer, one of a corner
struct HV { float4 at [[position]]; half4 c; };
struct HF { float4 at [[position]]; half4 c [[flat]]; };
struct FV { float4 at [[position]]; float4 c; };
struct FF { float4 at [[position]]; float4 c [[flat]]; };
struct HN { float4 at [[position]]; half4 c [[center_no_perspective]]; };
struct HT { float4 at [[position]]; float2 uv; half4 c; float2 more; };
struct In { float2 at [[attribute(0)]]; half4 c [[attribute(1)]]; };
vertex HV v_half4(uint i [[vertex_id]], constant float4 *c [[buffer(0)]]) { return { corner(i, 0.75).at, half4(c[i]) }; }
vertex HF v_half4_flat(uint i [[vertex_id]], constant float4 *c [[buffer(0)]]) { return { corner(i, 0.75).at, half4(c[i]) }; }
vertex FV v_float4(uint i [[vertex_id]], constant float4 *c [[buffer(0)]]) { return { corner(i, 0.75).at, c[i] }; }
vertex FF v_float4_flat(uint i [[vertex_id]], constant float4 *c [[buffer(0)]]) { return { corner(i, 0.75).at, c[i] }; }
vertex HN v_half4_screen(uint i [[vertex_id]], constant float4 *c [[buffer(0)]]) { return { corner(i, 0.75).at, half4(c[i]) }; }
vertex HT v_half4_uv(uint i [[vertex_id]], constant float4 *c [[buffer(0)]]) { V v = corner(i, 0.75); return { v.at, v.uv, half4(c[i]), v.uv * 2 }; }
vertex HV v_attribute(In v [[stage_in]]) { return { float4(v.at, 0, 1), v.c }; }
fragment half4 f_half4(HV v [[stage_in]]) { return v.c; }
fragment half4 f_half4_flat(HF v [[stage_in]]) { return v.c; }
fragment half4 f_float4(FV v [[stage_in]]) { return half4(v.c); }
fragment half4 f_float4_flat(FF v [[stage_in]]) { return half4(v.c); }
fragment half4 f_half4_screen(HN v [[stage_in]]) { return v.c; }
fragment half4 f_half4_uv(HT v [[stage_in]]) { return v.c * half(0.5 + 0.25 * v.uv.x + 0.125 * v.more.y); }
fragment half4 f_constant(V v [[stage_in]], constant half4 &c [[buffer(0)]]) { return c; }
// A varying of each interpolation, on a quad whose corners are at different distances
#define VARYING(name, how) struct D_##name { float4 at [[position]]; float2 c [[how]]; half e [[how]]; }; \\
  vertex D_##name v_##name(uint i [[vertex_id]]) { const float w[4] = { 1, 2.5, 3.5, 1.5 }; V v = corner(i, 0.75); return { v.at * w[i], v.uv, half(v.uv.x * v.uv.y) }; } \\
  fragment half4 f_##name(D_##name v [[stage_in]]) { return half4(half2(v.c), v.e, 1); }
VARYING(center_perspective, center_perspective) VARYING(center_no_perspective, center_no_perspective)
VARYING(centroid_perspective, centroid_perspective) VARYING(centroid_no_perspective, centroid_no_perspective)
VARYING(sample_perspective, sample_perspective) VARYING(sample_no_perspective, sample_no_perspective) VARYING(flat, flat)
// Values of two and three interpolations in the same four words of a vertex (G1181 of card #3195), on that quad and on a flat one
#define MIXED(name, T, a, b, c, d) struct M_##name { float4 at [[position]]; T p [[a]]; T q [[b]]; T r [[c]]; T s [[d]]; }; \\
  static M_##name mixed_##name(uint i, float w) { const float4 k[4] = { float4(0.8, 0.3, 0.2, 1), float4(0.1, 0.6, 0.9, 0.5), float4(0.3, 0.7, 0.1, 0.25), float4(0.5, 0.2, 0.6, 0.75) }; \\
    return { corner(i, 0.75).at * w, T(k[i].x), T(k[i].y), T(k[i].z), T(k[i].w) }; } \\
  vertex M_##name v_mixed_##name(uint i [[vertex_id]]) { return mixed_##name(i, 1); } \\
  vertex M_##name v_mixed_##name##_deep(uint i [[vertex_id]]) { const float w[4] = { 1, 2.5, 3.5, 1.5 }; return mixed_##name(i, w[i]); } \\
  fragment half4 f_mixed_##name(M_##name v [[stage_in]]) { return half4(v.p, v.q, v.r, v.s); }
MIXED(two, float, center_perspective, flat, center_perspective, flat) MIXED(two_half, half, center_perspective, flat, center_perspective, flat)
MIXED(three, float, center_perspective, center_no_perspective, flat, flat) MIXED(three_half, half, center_perspective, center_no_perspective, flat, flat)
// A texture coordinate with a divisor of its own, on the same quad
struct Q { float4 at [[position]]; float3 c; };
static Q divided(uint i, float w) { V v = corner(i, 0.75); float q = 1 + 0.6 * (i & 1) + 0.9 * (i >> 1); return { v.at * w, float3(v.uv, 1) * q }; }
vertex Q v_divide(uint i [[vertex_id]]) { return divided(i, 1); }
vertex Q v_divide_deep(uint i [[vertex_id]]) { const float w[4] = { 1, 2.5, 3.5, 1.5 }; return divided(i, w[i]); }
fragment half4 f_divide(Q v [[stage_in]]) { return half4(half2(v.c.xy / v.c.z), 0.25h, 1); }
fragment half4 f_divide_texture(Q v [[stage_in]], texture2d<half> t [[texture(0)]]) { return t.sample(near, v.c.xy / v.c.z); }
// Programs that make a colour with a constant or a computed channel beside the colour that the pixel holds
fragment half4 f_keep_one(V v [[stage_in]], half4 d [[color(0)]]) { return half4(0.25h, d.gba); }
fragment half4 f_keep_two(V v [[stage_in]], half4 d [[color(0)]]) { return half4(0.25h, half(v.uv.x) * 0.5h, d.b, 1); }
fragment half4 f_keep_mix(V v [[stage_in]], half4 d [[color(0)]], texture2d<half> t [[texture(0)]]) { half4 s = t.sample(lin, v.uv) * 0.5h; return half4(0.125h, s.g, s.b, s.a) + d * (1 - s.a); }
fragment half4 f_keep_alpha(V v [[stage_in]], half4 d [[color(0)]], constant half4 &c [[buffer(0)]]) { half a = half(v.uv.y) * c.a; return half4(0, 0, a, a) + d * (1 - a); }
// Programs that hold the place of another pixel, two half floats or the values of a loop when they load their own pixel (G620 of card #3097)
fragment half4 f_other_place(V v [[stage_in]], half4 d [[color(0)]]) { ushort2 a = ushort2(v.at.xy) ^ ushort2(8, 3); if (all(a == 999)) discard_fragment(); return half4(half2(a) / 64, d.ba); }
fragment half4 f_other_half(V v [[stage_in]], half4 d [[color(0)]]) { half2 a = half2(v.uv) * 0.5h + 0.25h; if (a.x + a.y == 7) discard_fragment(); return half4(a, d.ba); }
fragment half4 f_other_loop(V v [[stage_in]], half4 d [[color(0)]], constant half4 &c [[buffer(0)]]) {
  ushort2 a = ushort2(v.at.xy) ^ ushort2(8, 3); for (half i = 0; i < c.a * 6; i++) { if (a.x > a.y) a.x = a.x * 3 + 1; else a.y = a.y * 5 + 7; }
  a &= 31; if (all(a == 999)) discard_fragment(); return half4(half2(a) / 32, d.ba);
}
// Programs of several samples that load their pixel and run one time a pixel (G621 of card #3153). f_each gives each sample a colour of
// its own, and f_samples_* read every sample back, side by side
fragment half4 f_each(V v [[stage_in]], uint s [[sample_id]]) { half4 q = quads(v.uv); half n = half(s); return half4(q.r * (0.25h + n * 0.25h), q.g * (1 - n * 0.25h), 0.125h + n * 0.25h, 1); }
struct Some { half4 c [[color(0)]]; uint m [[sample_mask]]; };
fragment Some f_fetch_some(V v [[stage_in]], half4 d [[color(0)]]) { Some o; o.c = half4(d.b, d.r, d.g * 0.5h, d.a); o.m = 5; return o; }
fragment half4 f_samples_4(V v [[stage_in]], texture2d_ms<half> t [[texture(0)]]) { uint2 p = uint2(v.at.xy); return t.read(p / 2, (p.x & 1) + (p.y & 1) * 2); }
fragment half4 f_samples_2(V v [[stage_in]], texture2d_ms<half> t [[texture(0)]]) { uint2 p = uint2(v.at.xy); return t.read(p / 2, p.x & 1); }
// A quad whose corners are in pixels of a target of 256, each with its place in the picture, as a scrolled view has them (card #3183)
vertex V v_place(uint i [[vertex_id]], constant float4 *c [[buffer(0)]]) { V v; v.at = float4(c[i].x / 128 - 1, 1 - c[i].y / 128, 0, 1); v.uv = c[i].zw; return v; }
fragment float4 f_place(V v [[stage_in]]) { return float4(v.uv, v.at.xy); }
// Samples near the border of two texels: the column is the distance from it in steps of 1/65536 texel, the row the texel
static float2 beside(V v) { int2 p = int2(v.at.xy); return float2(p.y + float(p.x - 128) / 65536, p.y + float(p.x - 128) / 4096) / 256; }
fragment half4 f_beside_near(V v [[stage_in]], texture2d<half> t [[texture(0)]]) { return t.sample(near, beside(v)); }
fragment half4 f_beside_lin(V v [[stage_in]], texture2d<half> t [[texture(0)]]) { return t.sample(lin, beside(v)); }
// Nearest samples at the floats around the border of two texels, up to three pictures away, for each way past the edge. The row chooses the
// texel, the column the step of a float from its border, in x and in y. way.x is the way, then comes one over each size, so that a product is all
// that the GPU rounds. Red is the texel (1 + x + 1024 y, 0 for none), green its layer or depth
static float around(int n, float part, int step) { return n ? as_type<float>(as_type<int>(float(n) * part) + step) : float(step) * 0x1p-28f; }
template <typename T, typename C> static float4 wrapped(T t, C c, int way) {
  constexpr sampler clamped(filter::nearest, address::clamp_to_edge), again(filter::nearest, address::repeat);
  constexpr sampler turned(filter::nearest, address::mirrored_repeat), zero(filter::nearest, address::clamp_to_zero);
  return way == 0 ? t.sample(clamped, c) : way == 1 ? t.sample(again, c) : way == 2 ? t.sample(turned, c) : t.sample(zero, c);
}
static float2 places(V v, int2 size, float4 way) {
  int2 p = int2(v.at.xy); int2 n = (p.y - 128) * size * 3 / 128;
  return float2(around(n.x, way.y, p.x % 16 - 8), around(n.y, way.z, p.x / 16 - 8));
}
fragment float4 f_wrap_2d(V v [[stage_in]], texture2d<float> t [[texture(0)]], constant float4 &way [[buffer(0)]]) {
  float2 c = places(v, int2(t.get_width(), t.get_height()), way); return float4(wrapped(t, c, way.x).xy, c);
}
fragment float4 f_wrap_3d(V v [[stage_in]], texture3d<float> t [[texture(0)]], constant float4 &way [[buffer(0)]]) {
  float2 c = places(v, int2(t.get_width(), t.get_depth()), way); return float4(wrapped(t, float3(c.x, 0.5, c.y), way.x).xy, c);
}
kernel void k_image(texture2d<half, access::write> o [[texture(0)]], uint2 p [[thread_position_in_grid]]) { o.write(wave(p) * 0.913h, p); }
// Samples at coordinates in texels, in a layer of an array and in a 3D picture, past each edge too
constexpr sampler texels(coord::pixel, filter::linear, address::clamp_to_edge);
kernel void k_texels_array(texture2d<half, access::write> o [[texture(0)]], texture2d_array<half> t [[texture(1)]], uint2 p [[thread_position_in_grid]]) {
  o.write(t.sample(texels, float2(p) * float2(0.28125, 0.21875) - 0.5, p.x / 16 + p.y / 32), p);
}
kernel void k_texels_3d(texture2d<half, access::write> o [[texture(0)]], texture3d<half> t [[texture(1)]], uint2 p [[thread_position_in_grid]]) {
  o.write(t.sample(texels, float3(float2(p) * float2(0.28125, 0.21875) - 0.5, (p.x + p.y) * 0.0703125 - 0.25)), p);
}
kernel void k_float(texture2d<float, access::write> o [[texture(0)]], uint2 p [[thread_position_in_grid]]) {
  o.write(float4(p.x * 0.01571 + 0.0003, p.y * 0.01571 + 0.0003, (p.x + p.y * 64) * 0.000243, 1 - p.x * 0.0123) * 0.913, p);
}
kernel void k_buffer(device half4 *o [[buffer(0)]], uint2 p [[thread_position_in_grid]]) { o[p.y * 64 + p.x] = wave(p) * 1.37h - 0.2h; }
kernel void k_blur(texture2d<half> t [[texture(0)]], texture2d<half, access::write> o [[texture(1)]], uint2 p [[thread_position_in_grid]]) {
  o.write(blur(t, (float2(p) + 0.5) / 64, float2(1.0 / 64, 0)), p);
}
kernel void k_copy(texture2d<half> t [[texture(0)]], texture2d<half, access::write> o [[texture(1)]], uint2 p [[thread_position_in_grid]]) { o.write(t.read(p + 9), p); }
kernel void k_group(texture2d<half, access::write> o [[texture(0)]], threadgroup half4 *g [[threadgroup(0)]], uint2 p [[thread_position_in_grid]],
    uint l [[thread_index_in_threadgroup]]) {
  g[l] = wave(p); threadgroup_barrier(mem_flags::mem_threadgroup); o.write((g[l] + g[l ^ 7] + g[l ^ 56] + g[l ^ 63]) * 0.25h, p);
}
// The same with a register as the index of the stores and loads (card #3180). The load at the index named far is past the group's memory and reads 0. An
// index read as signed takes it from the first half, and an index with another stride takes other places
kernel void k_index(texture2d<half, access::write> o [[texture(0)]], threadgroup half4 *g [[threadgroup(0)]], uint2 p [[thread_position_in_grid]],
    uint l [[thread_index_in_threadgroup]], uint2 n [[threads_per_threadgroup]]) {
  threadgroup half4 *h = g + n.x * n.y; ushort i = ushort(l), j = ushort(l ^ 21), far = ushort(l + 65472);
  g[i] = 1.0h - wave(p); h[j] = wave(p); threadgroup_barrier(mem_flags::mem_threadgroup); o.write((h[i] + h[ushort(i ^ 7)]) * 0.5h + h[far], p);
}
// A kernel whose group fills a block of pixels in tile memory, and one thread writes the whole block into the picture
struct Cell { half4 c; };
kernel void k_block(texture2d<half, access::write> o [[texture(0)]], imageblock<Cell> b, uint2 p [[thread_position_in_grid]],
    ushort2 l [[thread_position_in_threadgroup]]) {
  threadgroup_imageblock Cell *d = b.data(l); d->c = wave(p) * 0.913h;
  threadgroup_barrier(mem_flags::mem_threadgroup_imageblock); if (all(l == 0)) o.write(b.slice(d->c), p);
}
// A group of 9 by 18 threads in a block of 16 by 32: each thread reads what the one across the group wrote
kernel void k_block_part(texture2d<half, access::write> o [[texture(0)]], imageblock<Cell> b, uint2 p [[thread_position_in_grid]],
    ushort2 l [[thread_position_in_threadgroup]]) {
  b.data(l)->c = wave(p) * 0.913h; threadgroup_barrier(mem_flags::mem_threadgroup_imageblock); o.write(b.data(ushort2(8, 17) - l)->c, p);
}`;

// --- the bridge: a struct goes to Metal as the bytes of an NSInvocation argument, since the bridge knows no Metal struct
const B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
function data(view) {
  const b = new Uint8Array(view.buffer), out = [];
  for (let i = 0; i < b.length; i += 3) {
    const n = (b[i] << 16) | ((b[i + 1] || 0) << 8) | (b[i + 2] || 0);
    out.push(B64[n >> 18] + B64[(n >> 12) & 63] + (i + 1 < b.length ? B64[(n >> 6) & 63] : "=") + (i + 2 < b.length ? B64[n & 63] : "="));
  }
  return $.NSData.alloc.initWithBase64EncodedStringOptions($(out.join("")), 0);
}
const u64 = (...a) => { const v = new DataView(new ArrayBuffer(a.length * 8)); a.forEach((x, i) => v.setUint32(i * 8, x, true)); return data(v); };
const f64 = (...a) => data(new Float64Array(a));
const f32 = (...a) => data(new Float32Array(a));
function address(value) { const d = $.NSMutableData.dataWithLength(8); value.getValue(d.mutableBytes); return d; }
const pointer = p => address($.NSValue.valueWithPointer(p));
const object = o => address($.NSValue.valueWithNonretainedObject(o));
function send(target, selector, args, result) {
  const call = $.NSInvocation.invocationWithMethodSignature(target.methodSignatureForSelector(selector));
  call.selector = selector; args.forEach((a, i) => call.setArgumentAtIndex(a.bytes, i + 2)); call.invokeWithTarget(target);
  if (!result) return;
  const d = $.NSMutableData.dataWithLength(8); call.getReturnValue(d.mutableBytes); return d;
}
const region = (w, h) => u64(0, 0, 0, w, h, 1);

let dev, lib, queue, tries, failed = false;
const pipes = {}, VERTEX = {};
function must(value, error, what) { if (!value || value.isNil()) throw Error(what + ": " + (error[0] && !error[0].isNil() ? error[0].localizedDescription.js : "nil")); return value; }
function library() {
  if (lib) return;
  const options = $.MTLCompileOptions.alloc.init, error = Ref(); options.languageVersion = 196608;
  lib = must(dev.newLibraryWithSourceOptionsError($(MSL), options, error), error, "library"); queue = dev.newCommandQueue;
}
function texture(f, w, h, o = {}) {
  const d = $.MTLTextureDescriptor.texture2DDescriptorWithPixelFormatWidthHeightMipmapped(F[f], w, h || w, !!o.mips);
  d.usage = o.usage || 5; d.storageMode = o.storage === undefined ? 2 : o.storage;
  if (o.samples) { d.textureType = 4; d.sampleCount = o.samples; }
  if (o.layers) { d.textureType = 3; d.arrayLength = o.layers; }
  const t = o.surface ? dev.newTextureWithDescriptorIosurfacePlane(d, o.surface, o.plane || 0) : dev.newTextureWithDescriptor(d);
  if (t.isNil()) throw Error("no texture of " + f);
  return t;
}
const shared = (f, w, h) => texture(f, w, h, { storage: 0, usage: 7 });
// The blend modes: operation, source and destination factors of the colours, then of the alpha
const BLEND = { over: [0, 1, 5, 0, 1, 5], add: [0, 1, 1, 0, 1, 1], multiply: [0, 6, 0, 0, 8, 0], screen: [0, 1, 3, 0, 1, 5],
  destout: [0, 0, 5, 0, 0, 5], max: [4, 1, 1, 4, 1, 1], subtract: [2, 1, 1, 0, 1, 5], mask: null };
function pipeline(vertex, fragment, formats, o = {}) {
  const key = [vertex, fragment, formats, o.blend, o.samples, o.vertex].join();
  if (pipes[key]) return pipes[key];
  const d = $.MTLRenderPipelineDescriptor.alloc.init, error = Ref();
  d.vertexFunction = lib.newFunctionWithName(vertex); d.fragmentFunction = lib.newFunctionWithName(fragment);
  if (o.samples) d.rasterSampleCount = o.samples;
  if (VERTEX[o.vertex]) d.vertexDescriptor = VERTEX[o.vertex]();
  formats.forEach((f, i) => {
    const a = d.colorAttachments.objectAtIndexedSubscript(i), b = BLEND[o.blend]; a.pixelFormat = F[f];
    if (o.blend === "mask") a.writeMask = 9;
    if (b) { a.blendingEnabled = true; [a.rgbBlendOperation, a.sourceRGBBlendFactor, a.destinationRGBBlendFactor,
      a.alphaBlendOperation, a.sourceAlphaBlendFactor, a.destinationAlphaBlendFactor] = b; }
  });
  return pipes[key] = must(dev.newRenderPipelineStateWithDescriptorError(d, error), error, "pipeline " + fragment);
}
// One command buffer. The emulator's GPU can refuse the first passes of a process (G15b), so a failed one is sent again.
function commands(body) {
  let error = "";
  for (let i = 1; i <= 3; i++) {
    const c = queue.commandBuffer; body(c); c.commit; c.waitUntilCompleted; tries = Math.max(tries, i);
    if (c.status == 4) return;
    error = c.error.isNil() ? "status " + c.status : c.error.localizedDescription.js;
  }
  failed = true; throw Error("the GPU: " + error);
}
const CLEAR = [0.25, 0.5, 0.75, 1];
// A pass: `targets` are [texture, format, stored], `draws` are {v, f, textures, constants, blend}
function pass(c, targets, draws, o = {}) {
  const d = $.MTLRenderPassDescriptor.renderPassDescriptor;
  targets.forEach(([t, , stored = true], i) => {
    const a = d.colorAttachments.objectAtIndexedSubscript(i); a.texture = t; a.loadAction = o.load && !i ? 1 : 2; a.storeAction = stored ? 1 : 0;
    if (o.slice) a.slice = o.slice;
    if (o.resolve) { a.resolveTexture = o.resolve; a.storeAction = 2; }
    send(a, "setClearColor:", [f64(...(i ? [0, 0, 0, 0] : o.clear || CLEAR))]);
  });
  const e = c.renderCommandEncoderWithDescriptor(d);
  if (o.scissor) send(e, "setScissorRect:", [u64(...o.scissor)]);
  for (const w of draws) {
    e.setRenderPipelineState(pipeline(w.v || "v_full", w.f, targets.map(t => t[1]), { blend: w.blend, samples: o.samples, vertex: w.vertex }));
    if (w.scissor) send(e, "setScissorRect:", [u64(...w.scissor)]);
    (w.textures || []).forEach((t, i) => e.setFragmentTextureAtIndex(t, i));
    if (w.constants) e.setFragmentBytesLengthAtIndex(w.constants.bytes, w.constants.length, 0);
    if (w.corners) e.setVertexBytesLengthAtIndex(w.corners.bytes, w.corners.length, 0);
    if (w.indices) send(e, "drawIndexedPrimitives:indexCount:indexType:indexBuffer:indexBufferOffset:", [u64(3), u64(6), u64(w.wide), object(w.indices), u64(0)]);
    else e.drawPrimitivesVertexStartVertexCount(4, 0, 4);
  }
  e.endEncoding;
}
function compute(c, name, textures, o = {}) {
  const error = Ref();
  const p = pipes[name] = pipes[name] || must(dev.newComputePipelineStateWithFunctionError(lib.newFunctionWithName(name), error), error, name);
  const e = c.computeCommandEncoder; e.setComputePipelineState(p); textures.forEach((t, i) => e.setTextureAtIndex(t, i));
  if (o.buffer) send(e, "setBuffer:offset:atIndex:", [object(o.buffer), u64(0), u64(0)]);
  if (o.group) e.setThreadgroupMemoryLengthAtIndex(o.group, 0);
  if (o.block) send(e, "setImageblockWidth:height:", [u64(o.block[0]), u64(o.block[1])]);
  const g = o.threads || o.block || [8, 8]; send(e, "dispatchThreadgroups:threadsPerThreadgroup:", [o.block ? u64(64 / g[0] | 0, 64 / g[1] | 0, 1) : u64(o.groups || 8, o.groups || 8, 1), u64(...g, 1)]); e.endEncoding;
}
function read(t, f, w, h) {
  const out = $.NSMutableData.dataWithLength(w * h * bpp(f));
  send(t, "getBytes:bytesPerRow:fromRegion:mipmapLevel:", [pointer(out.mutableBytes), u64(w * bpp(f)), region(w, h), u64(0)]);
  return { bytes: out, format: f, width: w, height: h };
}
function upload(f, w, h, value) {
  const n = bpp(f), b = new Uint8Array(w * h * n), t = shared(f, w, h);
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) for (let k = 0; k < n; k++) b[(y * w + x) * n + k] = value(x, y, k);
  const d = data(b); send(t, "replaceRegion:mipmapLevel:withBytes:bytesPerRow:", [region(w, h), u64(0), pointer(d.bytes), u64(w * n)]);
  return t;
}
function draw(f, draws, o = {}) { const w = o.size || 64, t = shared(f, w); commands(c => pass(c, [[t, f]], draws, o)); return read(t, f, w, w); }
// A picture of `f` that the GPU may keep in a layout of its own (private storage), then read by a program
function through(f, first, then, o = {}) {
  const t = texture(f, 64), out = shared("rgba16f", 64);
  commands(c => { pass(c, [[t, f]], first, o); pass(c, [[out, "rgba16f"]], then(t)); }); return read(out, "rgba16f", 64, 64);
}
const glyph = (x, y) => ((x >> 2) + (y >> 3)) % 3 == 0 ? 255 : (x * 4) & 255;

const S = {};
for (const f of ["rgba8", "rgba8s", "bgra8", "bgra8s", "rgb10a2", "bgr10a2", "rgba16", "rgba16f", "rgba32f", "rg11b10f", "r8", "rg8", "r16f", "rg16f", "bgra10xr", "bgr10xr"])
  S["solid_" + f] = () => draw(f, [{ v: "v_inset", f: "f_quads" }]);
for (const f of ["bgra8", "bgra8s", "bgr10a2", "rgba16f", "rg11b10f", "r8", "rg8", "bgra10xr"]) {
  S["sample_" + f] = () => through(f, [{ v: "v_inset", f: "f_quads" }], t => [{ f: "f_near", textures: [t] }]);
  S["read_" + f] = () => through(f, [{ v: "v_inset", f: "f_quads" }], t => [{ f: "f_read", textures: [t] }]);
}
for (const f of ["bgra8", "bgr10a2", "rgba16f"]) {
  S["fetch_" + f] = () => draw(f, [{ v: "v_inset", f: "f_quads" }, { v: "v_half", f: "f_fetch" }]);
  S["layer_" + f] = () => {
    const t = shared(f, 64), l = texture("rgba16f", 64, 64, { storage: 3, usage: 4 });
    commands(c => pass(c, [[t, f], [l, "rgba16f", false]], [{ v: "v_inset", f: "f_quads" }, { v: "v_half", f: "f_layer" }, { f: "f_compose" }])); return read(t, f, 64, 64);
  };
  S["blur_" + f] = () => {
    const out = shared(f, 128), t = [128, 64, 32, 32, 64].map(n => texture(f, n));
    commands(c => {
      pass(c, [[t[0], f]], [{ v: "v_inset", f: "f_quads" }]);
      ["f_lin", "f_lin", "f_blurx", "f_blury"].forEach((p, i) => pass(c, [[t[i + 1], f]], [{ f: p, textures: [t[i]] }]));
      pass(c, [[out, f]], [{ f: "f_lin", textures: [t[4]] }]);
    });
    return read(out, f, 128, 128);
  };
}
// A later pass that loads the picture and draws a rounded corner over a part of it, as a window server does when a part of
// the screen changes: in the whole target, in a part of it, and there with a second target that is not stored
for (const f of ["bgra8", "bgr10a2", "rgba16f"]) for (const [name, scissor, second] of [["", null], ["_part", [5, 7, 40, 30]], ["_layer", [5, 7, 40, 30], true]])
  S["load_" + f + name] = () => {
    const t = texture(f, 64), out = shared("rgba16f", 64), l = second && texture("rgba16f", 64, 64, { storage: 3, usage: 4 });
    commands(c => pass(c, [[t, f]], [{ v: "v_inset", f: "f_quads" }]));
    commands(c => pass(c, [[t, f], ...(l ? [[l, "rgba16f", false]] : [])], l ? [{ v: "v_half", f: "f_layer" }, { f: "f_compose" }] : [{ f: "f_round", blend: "over" }], { load: true, scissor }));
    commands(c => pass(c, [[out, "rgba16f"]], [{ f: "f_near", textures: [t] }])); return read(out, "rgba16f", 64, 64);
  };
for (const m of Object.keys(BLEND)) S["blend_" + m] = () => draw("bgra8", [{ v: "v_inset", f: "f_quads" }, { v: "v_half", f: "f_over", blend: m }]);
for (const f of ["rgba16f", "bgr10a2", "bgra8s"]) S["over_" + f] = () => draw(f, [{ v: "v_inset", f: "f_quads" }, { v: "v_half", f: "f_over", blend: "over" }]);
const CORNERS = [0.8, 0.3, 0.2, 1, 0.1, 0.6, 0.9, 1, 0.3, 0.7, 0.1, 1, 0.5, 0.2, 0.6, 0.5], FLAT = [1, 2, 3, 4].flatMap(() => [0.8, 0.3, 0.2, 1]);
for (const k of ["half4", "half4_flat", "float4", "float4_flat", "half4_screen", "half4_uv"]) {
  S["vary_" + k] = () => draw("bgra8", [{ v: "v_" + k, f: "f_" + k, corners: f32(...CORNERS) }]);
  if (!k.includes("flat")) S["vary_same_" + k] = () => draw("bgra8", [{ v: "v_" + k, f: "f_" + k, corners: f32(...FLAT) }]);
}
// The colours as vertex attributes, in the formats float4, half4 and four bytes: format, bytes, and the bytes of 0.8 0.3 0.2 1
const half = x => { if (!x) return 0; const e = Math.floor(Math.log2(x)); return ((e + 15) << 10) | Math.round((x / 2 ** e - 1) * 1024); };
const ATTRIBUTES = { float4: [31, 16, c => new Float32Array(c)], half4: [27, 8, c => new Uint16Array(c.map(half))], uchar4: [9, 4, c => new Uint8Array(c.map(x => Math.round(x * 255)))] };
const AT = [-0.75, -0.75, 0.75, -0.75, -0.75, 0.75, 0.75, 0.75];
for (const k in ATTRIBUTES) {
  const [format, bytes, pack] = ATTRIBUTES[k], stride = 8 + bytes;
  VERTEX[k] = () => {
    const d = $.MTLVertexDescriptor.vertexDescriptor, a = d.attributes.objectAtIndexedSubscript(0), b = d.attributes.objectAtIndexedSubscript(1);
    a.format = 29; a.offset = 0; a.bufferIndex = 0; b.format = format; b.offset = 8; b.bufferIndex = 0; d.layouts.objectAtIndexedSubscript(0).stride = stride; return d;
  };
  const corners = () => {
    const out = new Uint8Array(4 * stride);
    for (let i = 0; i < 4; i++) { out.set(new Uint8Array(new Float32Array(AT.slice(i * 2, i * 2 + 2)).buffer), i * stride); out.set(new Uint8Array(pack(CORNERS.slice(i * 4, i * 4 + 4)).buffer), i * stride + 8); }
    return data(out);
  };
  S["attribute_" + k] = () => draw("bgra8", [{ v: "v_attribute", f: "f_half4", vertex: k, corners: corners() }]);
  // Two triangles of an index buffer: of its exact size, with 20 bytes behind them, and in 32 bits
  const QUAD = [0, 1, 2, 1, 3, 2];
  for (const [name, list, type] of [["", new Uint16Array(QUAD), 0], ["_long", new Uint16Array([...QUAD, ...Array(10).fill(0)]), 0], ["_32", new Uint32Array(QUAD), 1]]) if (k == "half4")
    S["attribute_indexed" + name] = () => {
      const i = data(list), indices = dev.newBufferWithBytesLengthOptions(i.bytes, i.length, 0);
      return draw("bgra8", [{ v: "v_attribute", f: "f_half4", vertex: k, corners: corners(), indices, wide: type }]);
    };
}
// A checkerboard of single texels whose red and green name the texel, drawn at a part of a pixel: at a scale of 1 and 2, through both
// filters, and the coordinates themselves. `beside` is a step of 1/1024 to each side of a half
const board = (w, h) => upload("rgba8", w, h, (x, y, k) => [x, y, (x + y) & 1 ? 255 : 0, 255][k]);
for (const scale of [1, 2]) for (const [name, part] of [["0", 0], ["25", 0.25], ["50", 0.5], ["75", 0.75], ["below", 0.5 - 1 / 1024], ["above", 0.5 + 1 / 1024]])
  for (const k of ["near", "lin", "place"]) S["tie_" + k + "_x" + scale + "_" + name] = () => {
    const [w, h] = [201 / scale | 0, 173 / scale | 0], [x, y] = [23 + part, 41 + part], [r, b] = [x + w * scale, y + h * scale];
    return draw(k === "place" ? "rgba32f" : "rgba8", [{ v: "v_place", f: "f_" + k, textures: k === "place" ? [] : [board(w, h)], corners: f32(x, b, 0, 1, r, b, 1, 1, x, y, 0, 0, r, y, 1, 0) }], { size: 256 });
  };
for (const k of ["near", "lin"]) S["tie_beside_" + k] = () => draw("rgba8", [{ f: "f_beside_" + k, textures: [board(256, 256)] }], { size: 256 });
// The same for each way past the edge, in pictures whose sizes are no powers of two, but for one, and in a 3D picture
for (const [way, name] of ["clamp", "repeat", "mirror", "zero"].entries()) for (const [w, h, deep] of [[201, 173], [256, 100], [21, 1, 13]])
  S["tie_wrap_" + name + "_" + w] = () => {
    const d = $.MTLTextureDescriptor.texture2DDescriptorWithPixelFormatWidthHeightMipmapped(F.rgba32f, w, h, false);
    d.storageMode = 0; d.usage = 1; if (deep) { d.textureType = 7; d.depth = deep; }
    const t = dev.newTextureWithDescriptor(d), all = new Float32Array(w * h * (deep || 1) * 4);
    for (let i = 0; i < all.length; i += 4) { const j = i >> 2; all[i] = 1 + j % w + 1024 * ((j / w | 0) % h); all[i + 1] = j / (w * h) | 0; }
    const bytes = data(all);
    send(t, "replaceRegion:mipmapLevel:slice:withBytes:bytesPerRow:bytesPerImage:", [u64(0, 0, 0, w, h, deep || 1), u64(0), u64(0), pointer(bytes.bytes), u64(w * 16), u64(w * h * 16)]);
    return draw("rgba32f", [{ f: deep ? "f_wrap_3d" : "f_wrap_2d", textures: [t], constants: f32(way, 1 / w, 1 / (deep || h), 0) }], { size: 256 });
  };
S.constant_half4 = () => draw("bgra8", [{ v: "v_inset", f: "f_constant", constants: data(new Uint16Array([0.8, 0.3, 0.2, 1].map(half))) }]);
S.quad_swap = () => draw("rgba16f", [{ f: "f_quad" }]);
S.slope = () => draw("rgba16f", [{ f: "f_slope" }]);
for (const f of ["rgba16f", "rgba8", "bgra8"]) S["kernel_image_" + f] = () => { const t = shared(f, 64); commands(c => compute(c, "k_image", [t])); return read(t, f, 64, 64); };
// 32-bit numbers, which each of these formats has to round
for (const f of ["rgba16f", "rgba8", "bgr10xr", "bgra10xr"]) S["kernel_float_" + f] = () => { const t = shared(f, 64); commands(c => compute(c, "k_float", [t])); return read(t, f, 64, 64); };
S.kernel_buffer = () => {
  const b = dev.newBufferWithLengthOptions(64 * 64 * 8, 0); commands(c => compute(c, "k_buffer", [], { buffer: b }));
  return { bytes: $.NSData.dataWithBytesLength(b.contents, 64 * 64 * 8), format: "rgba16f", width: 64, height: 64 };
};
S.kernel_blur = () => {
  const t = texture("rgba16f", 64), o = shared("rgba16f", 64);
  commands(c => { pass(c, [[t, "rgba16f"]], [{ v: "v_inset", f: "f_quads" }]); compute(c, "k_blur", [t, o]); }); return read(o, "rgba16f", 64, 64);
};
S.kernel_group = () => { const t = shared("rgba16f", 64); commands(c => compute(c, "k_group", [t], { group: 512 })); return read(t, "rgba16f", 64, 64); };
S.kernel_index = () => { const t = shared("rgba16f", 64); commands(c => compute(c, "k_index", [t], { group: 1024 })); return read(t, "rgba16f", 64, 64); };
for (const f of ["rgba16f", "rgba8"]) for (const g of [[32, 32], [32, 16], [16, 32], [16, 16], [16, 8], [8, 16], [8, 8], [4, 4]])
  S["kernel_block_" + g.join("x") + "_" + f] = () => { const t = shared(f, 64); commands(c => compute(c, "k_block", [t], { block: g })); return read(t, f, 64, 64); };
for (const k of ["center", "centroid", "sample"].flatMap(p => [p + "_perspective", p + "_no_perspective"]).concat("flat")) for (const n of [1, 4])
  S["varying_" + k + "_" + n] = () => {
    if (n === 1) return draw("rgba16f", [{ v: "v_" + k, f: "f_" + k }]);
    const t = texture("rgba16f", 64, 64, { samples: 4, storage: 2 }), out = shared("rgba16f", 64);
    commands(c => pass(c, [[t, "rgba16f"]], [{ v: "v_" + k, f: "f_" + k }], { samples: 4, resolve: out })); return read(out, "rgba16f", 64, 64);
  };
for (const k of ["two", "two_half", "three", "three_half"]) for (const d of ["", "_deep"])
  S["varying_mixed_" + k + d] = () => draw("rgba16f", [{ v: "v_mixed_" + k + d, f: "f_mixed_" + k }]);
for (const v of ["divide", "divide_deep"]) {
  S["varying_" + v] = () => draw("rgba16f", [{ v: "v_" + v, f: "f_divide" }]);
  S["varying_" + v + "_texture"] = () => through("bgra8", [{ v: "v_inset", f: "f_quads" }], t => [{ v: "v_" + v, f: "f_divide_texture", textures: [t] }]);
}
for (const k of ["one", "two", "mix", "alpha"]) for (const f of ["bgra8", "rgba16f"]) S["keep_" + k + "_" + f] = () => {
  const s = texture(f, 64); commands(c => pass(c, [[s, f]], [{ v: "v_inset", f: "f_quads" }]));
  return draw(f, [{ v: "v_inset", f: "f_quads" }, { v: "v_half", f: "f_keep_" + k, textures: [s], constants: data(new Uint16Array([0.2, 0.4, 0.6, 0.7].map(half))) }]);
};
for (const k of ["place", "half", "loop"]) for (const f of ["bgra8", "rgba16f"])
  S["other_" + k + "_" + f] = () => draw(f, [{ v: "v_inset", f: "f_quads" }, { v: "v_half", f: "f_other_" + k, constants: data(new Uint16Array([0.2, 0.4, 0.6, 0.5].map(half))) }]);
// The pixels at the border hold one colour, those inside one for each sample. The picture has all samples: 2 by 2 for a pixel (2 samples: the
// second row is the first again). `some` writes the samples 0 and 2 only, by a sample mask on the output
for (const n of [4, 2]) for (const k of ["load", "some"]) for (const f of ["bgra8", "rgba16f"])
  S["own_" + k + "_" + n + "_" + f] = () => {
    const t = texture(f, 64, 64, { samples: n }), out = shared(f, 128);
    commands(c => { pass(c, [[t, f]], [{ v: "v_inset", f: "f_each" }, { f: k === "load" ? "f_fetch" : "f_fetch_some" }], { samples: n }); pass(c, [[out, f]], [{ f: "f_samples_" + n, textures: [t] }]); });
    return read(out, f, 128, 128);
  };
S.kernel_block_part = () => { const t = shared("rgba16f", 64); commands(c => compute(c, "k_block_part", [t], { block: [16, 32], threads: [9, 18] })); return read(t, "rgba16f", 64, 64); };
// Eight pictures of 16 by 12, as an array and as one 3D picture, with another value in each channel of each texel
for (const [k, type] of [["array", 3], ["3d", 7]]) S["texels_" + k] = () => {
  const [w, h, n] = [16, 12, 8], d = $.MTLTextureDescriptor.texture2DDescriptorWithPixelFormatWidthHeightMipmapped(F.rgba8, w, h, false);
  d.textureType = type; d.storageMode = 0; d.usage = 1; if (type == 7) d.depth = n; else d.arrayLength = n;
  const t = dev.newTextureWithDescriptor(d), b = new Uint8Array(w * h * n * 4), o = shared("rgba16f", 64);
  for (let i = 0; i < b.length; i += 4) { const j = i >> 2, x = j % w, y = (j / w | 0) % h, z = j / (w * h) | 0; b.set([x * 16 + z, y * 20 + z * 4, z * 32 + (x ^ y), 255 - ((x * 7 + y * 5 + z * 3) & 127)], i); }
  const all = type == 7 ? [[0, n]] : Array.from({ length: n }, (_, i) => [i, 1]);
  for (const [z, deep] of all) {
    const part = data(b.slice(z * w * h * 4, (z + deep) * w * h * 4));
    send(t, "replaceRegion:mipmapLevel:slice:withBytes:bytesPerRow:bytesPerImage:", [u64(0, 0, 0, w, h, deep), u64(0), u64(z), pointer(part.bytes), u64(w * 4), u64(w * h * 4)]);
  }
  commands(c => compute(c, "k_texels_" + k, [o, t])); return read(o, "rgba16f", 64, 64);
};
// One picture of an array of 64, read through a view of a single picture. Each picture of the array has another colour
for (const f of ["bgra8", "rgba16f"]) S["view_of_array_" + f] = () => {
  const t = texture(f, 64, 64, { layers: 64, usage: 21 }), out = shared("rgba16f", 64);
  const view = n => t.newTextureViewWithPixelFormatTextureTypeLevelsSlices(F[f], 2, $.NSMakeRange(0, 1), $.NSMakeRange(n, 1));
  const each = [0, 1, 5, 6, 40, 63];
  commands(c => { for (const n of each) pass(c, [[t, f]], [{ v: "v_inset", f: "f_constant", constants: data(new Uint16Array([n / 64, 1 - n / 64, 0.25, 1].map(half))) }], { slice: n }); });
  commands(c => pass(c, [[out, "rgba16f"]], each.map((n, i) => ({ f: "f_near", textures: [view(n)], scissor: [(i % 3) * 21, i > 2 ? 32 : 0, 21, 32] })))); return read(out, "rgba16f", 64, 64);
};
// A kernel fills a picture that the GPU keeps in a layout of its own, and a draw reads it: the whole picture, a corner of one
// that a pass drew, a part of a drawn picture copied into a new one, and the same with each step in a command buffer of its own
for (const f of ["bgra8", "rgba16f"]) {
  const steps = { whole: t => [c => compute(c, "k_image", [t])],
    part: t => [c => pass(c, [[t, f]], [{ v: "v_inset", f: "f_quads" }]), c => compute(c, "k_image", [t], { groups: 3 })],
    copy: t => { const from = texture(f, 128); return [c => pass(c, [[from, f]], [{ v: "v_inset", f: "f_quads" }]), c => compute(c, "k_copy", [from, t])]; } };
  for (const k in steps) for (const apart of [false, true]) S["kernel_draw_" + k + (apart ? "_apart_" : "_") + f] = () => {
    const t = texture(f, 64, 64, { usage: 7 }), out = shared("rgba16f", 64);
    const all = [...steps[k](t), c => pass(c, [[out, "rgba16f"]], [{ f: "f_near", textures: [t] }])];
    if (apart) all.forEach(commands); else commands(c => all.forEach(step => step(c)));
    return read(out, "rgba16f", 64, 64);
  };
}
function surface(code, planes) {
  const s = $.IOSurface.alloc.initWithProperties($({ IOSurfaceWidth: 64, IOSurfaceHeight: 64, IOSurfacePixelFormat: code,
    ...(planes ? { IOSurfacePlaneInfo: planes.map(([w, n]) => ({ IOSurfacePlaneWidth: w, IOSurfacePlaneHeight: w, IOSurfacePlaneBytesPerElement: n })) } : { IOSurfaceBytesPerElement: 4 }) }));
  if (s.isNil()) throw Error("no surface"); return s;
}
function planes(c, s) {
  const y = texture("r8", 64, 64, { surface: s, storage: 0 }), k = texture("rg8", 32, 32, { surface: s, plane: 1, storage: 0 });
  pass(c, [[y, "r8"]], [{ f: "f_luma" }]); pass(c, [[k, "rg8"]], [{ f: "f_chroma" }]); return [y, k];
}
S.yuv_planes = () => {
  const s = surface(0x34323076, [[64, 1], [32, 2]]), out = shared("rgba8", 64);
  commands(c => { const t = planes(c, s); pass(c, [[out, "rgba8"]], [{ f: "f_yuv", textures: t }]); }); return read(out, "rgba8", 64, 64);
};
// One texture of both planes: the GPU makes RGB of it, by the range that the format of the surface names. An attachment of
// Core Video that names another matrix changes nothing here
for (const [name, code] of [["yuv_two_plane", 0x34323076], ["yuv_two_plane_full", 0x34323066]]) S[name] = () => {
  const s = surface(code, [[64, 1], [32, 2]]), out = shared("rgba16f", 64), t = texture("yuv8", 64, 64, { surface: s, storage: 0, usage: 1 });
  commands(c => { planes(c, s); }); commands(c => pass(c, [[out, "rgba16f"]], [{ f: "f_near", textures: [t] }])); return read(out, "rgba16f", 64, 64);
};
S.surface_bgra8 = () => {
  const s = surface(0x42475241), t = texture("bgra8", 64, 64, { surface: s, storage: 0 }), out = shared("bgra8", 64);
  commands(c => { pass(c, [[t, "bgra8"]], [{ v: "v_inset", f: "f_quads" }]); pass(c, [[out, "bgra8"]], [{ f: "f_near", textures: [t] }]); }); return read(out, "bgra8", 64, 64);
};
// A draw saves the picture of its pass into a texture, a second draw covers it, and a third puts a part of it back, as Core Animation
// does with the corners of a window (G448 of card #3028). Without a raster order group the real GPU reads old memory in 288 of the
// pixels. `apart` puts it back in a pass of its own, which needs no such group
for (const f of ["bgra8", "rgba16f"]) for (const apart of ["", "_apart"])
  S["save_" + (apart ? "apart_" : "order_") + f] = () => {
    const t = shared(f, 64), kept = texture("rgba16f", 64, 64, { usage: 7 });
    const first = [{ f: "f_quads" }, { v: "v_inset", f: "f_save" + apart, textures: [kept] }, { v: "v_inset", f: "f_ramp" }], last = [{ v: "v_half", f: "f_put" + apart, textures: [kept] }];
    commands(c => { if (apart) { pass(c, [[t, f]], first); pass(c, [[t, f]], last, { load: true }); } else pass(c, [[t, f]], [...first, ...last]); });
    return read(t, f, 64, 64);
  };
// The texture that a draw saved is the picture itself: of a varying, and of a colour of the tile of which one channel is computed (G550 of card #3058)
for (const f of ["bgra8", "rgba16f"]) for (const from of ["vary", "part"])
  S["save_" + from + "_" + f] = () => {
    const kept = shared(f, 64), t = texture("rgba16f", 64);
    commands(c => { pass(c, [[kept, f]], []); pass(c, [[t, "rgba16f"]], [{ f: "f_quads" }, { v: "v_inset", f: "f_save_" + from, textures: [kept] }]); });
    return read(kept, f, 64, 64);
  };
S.upload_bgra8 = () => draw("bgra8", [{ f: "f_near", textures: [upload("bgra8", 64, 64, (x, y, k) => [x * 4, y * 4, 255 - x * 4, 255][k])] }]);
S.text_r8 = () => draw("bgra8", [{ f: "f_mask", blend: "over", constants: f32(0.9, 0.9, 0.1, 1), textures: [upload("r8", 64, 64, glyph)] }]);
S.text_a8 = () => draw("bgra8", [{ f: "f_maska", blend: "over", constants: f32(0.1, 0.1, 0.1, 1), textures: [upload("a8", 64, 64, glyph)] }]);
S.colour_matrix = () => through("rgba16f", [{ v: "v_inset", f: "f_quads" }], t => [{ f: "f_matrix", textures: [t],
  constants: f32(1.5, -0.2, -0.1, 0, -0.4, 1.3, -0.4, 0, -0.1, -0.1, 1.5, 0, 0.05, 0.02, 0.1, 0) }]);
S.curve = () => draw("rgba16f", [{ f: "f_curve" }]);
S.gradient = () => draw("bgra8", [{ f: "f_ramp" }]);
S.gradient_radial = () => draw("bgra8", [{ f: "f_radial" }]);
S.rounded = () => draw("bgra8", [{ f: "f_round", blend: "over" }]);
S.shadow = () => draw("bgra8", [{ f: "f_shadow", blend: "over" }]);
S.gamut_rgba16f = () => draw("rgba16f", [{ f: "f_gamut" }]);
S.gamut_bgra10xr = () => draw("bgra10xr", [{ f: "f_gamut" }]);
S.wide_rgba16f = () => draw("rgba16f", [{ f: "f_wide" }]);
S.mips = () => {
  const t = texture("bgra8", 64, 64, { mips: true }), out = shared("bgra8", 16);
  commands(c => { pass(c, [[t, "bgra8"]], [{ v: "v_inset", f: "f_quads" }]); const b = c.blitCommandEncoder; b.generateMipmapsForTexture(t); b.endEncoding;
    pass(c, [[out, "bgra8"]], [{ f: "f_lin", textures: [t] }]); }); return read(out, "bgra8", 16, 16);
};
S.samples4 = () => {
  const m = texture("bgra8", 64, 64, { samples: 4, usage: 4 }), out = shared("bgra8", 64);
  commands(c => pass(c, [[m, "bgra8"]], [{ v: "v_inset", f: "f_quads" }], { samples: 4, resolve: out })); return read(out, "bgra8", 64, 64);
};
// Core Animation draws a layer tree of our own into a texture: the renderer that the window server uses for its layers
// `changes` are [what changes in the tree, the rectangle that is drawn again]: each is one more frame into the same texture
function layers(f, w, h, build, ...changes) {
  library();
  const t = shared(f, w, h), root = $.CALayer.layer;
  const r = $.CARenderer.rendererWithMTLTextureOptions(t, $.NSDictionary.dictionaryWithObjectForKey(queue, $.kCARendererMetalCommandQueue));
  if (r.isNil()) throw Error("no CARenderer");
  commands(c => pass(c, [[t, f]], [], { clear: [0, 0, 0, 0] }));
  const frame = (change, area) => {
    $.CATransaction.begin; $.CATransaction.setDisableActions(true); change(root);
    $.CATransaction.commit; $.CATransaction.flush;
    $.objc_msgSend(r, $.sel_registerName("beginFrameAtTime:timeStamp:"), $.CACurrentMediaTime(), null);
    r.addUpdateRect(area ? $.CGRectMake(...area) : r.bounds); r.render; r.endFrame;
    // The renderer commits to our queue, so a pass of ours that is done says that the picture is
    commands(c => pass(c, [[shared("r8", 8), "r8"]], []));
  };
  frame(() => { root.frame = $.CGRectMake(0, 0, w, h); build(root); r.layer = root; r.bounds = $.CGRectMake(0, 0, w, h); });
  for (const [change, area] of changes) frame(change, area);
  return read(t, f, w, h);
}
const colour = (r, g, b, a = 1) => $.CGColorCreateGenericRGB(r, g, b, a);
function part(parent, kind, x, y, w, h, set) { const l = $[kind].layer; l.frame = $.CGRectMake(x, y, w, h); set(l); parent.addSublayer(l); return l; }
function text(parent, words, x, y, size, c) {
  part(parent, "CATextLayer", x, y, 220, size * 1.5, l => { l.string = $(words); l.fontSize = size; l.foregroundColor = c; l.contentsScale = 1; });
}
function panel(dark) {
  const ink = dark ? colour(0.92, 0.92, 0.92) : colour(0.1, 0.1, 0.1), face = dark ? colour(0.16, 0.17, 0.19) : colour(0.93, 0.92, 0.9);
  return root => {
    root.backgroundColor = colour(0.2, 0.45, 0.6);
    const w = part(root, "CALayer", 28, 24, 200, 144, l => { l.backgroundColor = face; l.cornerRadius = 10; l.shadowOpacity = 0.6; l.shadowRadius = 8; l.shadowColor = colour(0, 0, 0); });
    text(w, "vmlab picture 3027", 14, 100, 16, ink); text(w, "small words 0123456789", 14, 78, 10, ink);
    part(w, "CALayer", 110, 14, 74, 24, l => { l.backgroundColor = colour(0.1, 0.45, 0.95); l.cornerRadius = 6; });
    part(w, "CALayer", 20, 14, 74, 24, l => { l.backgroundColor = dark ? colour(0.35, 0.36, 0.38) : colour(1, 1, 1); l.cornerRadius = 6; l.borderWidth = 1; l.borderColor = colour(0.5, 0.5, 0.5); });
  };
}
for (const f of ["bgra8", "rgba16f"]) for (const dark of [false, true]) S["ca_" + (dark ? "dark_" : "light_") + f] = () => layers(f, 256, 192, panel(dark));
S.ca_flat = () => layers("bgra8", 64, 64, r => { r.backgroundColor = colour(0.8, 0.3, 0.2); part(r, "CALayer", 16, 16, 32, 32, l => { l.backgroundColor = colour(0.1, 0.6, 0.9); }); });
S.ca_group = () => layers("bgra8", 64, 64, r => { r.backgroundColor = colour(0.8, 0.8, 0.2);
  const g = part(r, "CALayer", 8, 8, 48, 48, l => { l.backgroundColor = colour(0.9, 0.2, 0.2); l.opacity = 0.5; l.allowsGroupOpacity = true; });
  part(g, "CALayer", 12, 12, 24, 24, l => { l.backgroundColor = colour(0.1, 0.2, 0.9); }); });
S.ca_gradient = () => layers("bgra8", 64, 64, r => part(r, "CAGradientLayer", 0, 0, 64, 64, l => { l.colors = $([colour(1, 0.2, 0.1), colour(0.1, 0.3, 1)].map(c => ObjC.castRefToObject(c))); }));
S.ca_mask = () => layers("bgra8", 64, 64, r => { r.backgroundColor = colour(0.2, 0.7, 0.4);
  part(r, "CALayer", 8, 8, 48, 48, l => { l.backgroundColor = colour(0.9, 0.9, 0.9); l.cornerRadius = 16; l.masksToBounds = true; part(l, "CALayer", 0, 0, 48, 20, m => { m.backgroundColor = colour(0.7, 0.1, 0.5); }); }); });
S.ca_text = () => layers("bgra8", 220, 100, r => { r.backgroundColor = colour(1, 1, 1); [9, 13, 22].forEach((n, i) => text(r, "vmlab 3027 Quartz", 6, 6 + i * 28, n, colour(0, 0, 0))); });
// The filters and the backdrop layer of the window materials (CAFilter and CABackdropLayer, named in WebKit's QuartzCoreSPI.h)
function filter(kind, values = {}) { const f = $.CAFilter.filterWithType($(kind)); for (const k in values) f.setValueForKey($(values[k]), $(k)); return f; }
function stripes(r) {
  r.backgroundColor = colour(0.95, 0.6, 0.2);
  part(r, "CALayer", 0, 0, 40, 96, l => { l.backgroundColor = colour(0.1, 0.25, 0.8); }); part(r, "CALayer", 60, 30, 30, 50, l => { l.backgroundColor = colour(0.15, 0.7, 0.3); });
}
const list = (...a) => { const m = $.NSMutableArray.array; a.forEach(x => m.addObject(x)); return m; };
S.ca_blur = () => layers("bgra8", 96, 96, r => part(r, "CALayer", 0, 0, 96, 96, l => { stripes(l); l.filters = list(filter("gaussianBlur", { inputRadius: 6 })); }));
S.ca_saturate = () => layers("bgra8", 96, 96, r => part(r, "CALayer", 0, 0, 96, 96, l => { stripes(l); l.filters = list(filter("colorSaturate", { inputAmount: 1.8 })); }));
const backdrop = (...filters) => r => { stripes(r); part(r, "CABackdropLayer", 16, 16, 64, 64, l => { l.filters = list(...filters.map(([k, v]) => filter(k, v))); }); };
for (const f of ["bgra8", "rgba16f"]) S["ca_backdrop_" + f] = () => layers(f, 96, 96, backdrop(["gaussianBlur", { inputRadius: 8 }], ["colorSaturate", { inputAmount: 1.8 }]));
S.ca_backdrop_plain = () => layers("bgra8", 96, 96, backdrop());
for (const m of ["multiplyBlendMode", "screenBlendMode", "overlayBlendMode", "softLightBlendMode", "plusD", "plusL"])
  S["ca_mode_" + m.replace("BlendMode", "")] = () => layers("bgra8", 96, 96, r => { stripes(r);
    part(r, "CALayer", 16, 16, 64, 64, l => { l.backgroundColor = colour(0.6, 0.45, 0.7, 0.8); l.compositingFilter = filter(m); }); });

// The places of a desktop where a window shows its edges (card #3036): each kind of rounded layer over two colours, opaque and half clear
const INK = [0.93, 0.92, 0.9], sheet = (r, x, y, w, h, set) => part(r, "CALayer", x, y, w, h, l => { l.backgroundColor = colour(...INK); l.cornerRadius = 10; set(l); });
const shade = l => { l.shadowOpacity = 0.6; l.shadowRadius = 6; l.shadowOffset = $.CGSizeMake(0, -3); l.shadowColor = colour(0, 0, 0); };
const line = l => { l.borderWidth = 1; l.borderColor = colour(0.1, 0.1, 0.1, 0.5); };
const bar = l => part(l, "CALayer", 0, 46, 64, 18, m => { m.backgroundColor = colour(0.7, 0.1, 0.5); });
function cut(l) { const m = $.CALayer.layer; m.frame = $.CGRectMake(0, 0, 64, 64); m.cornerRadius = 10; m.backgroundColor = colour(0, 0, 0); l.cornerRadius = 0; bar(l); l.mask = m; }
const CORNER = { plain: () => {}, clip: l => { l.masksToBounds = true; bar(l); }, mask: cut, shadow: shade, border: line, curve: l => { l.cornerCurve = $("continuous"); },
  two: l => { l.maskedCorners = 3; }, clip_border: l => { l.masksToBounds = true; bar(l); line(l); }, shadow_border: l => { shade(l); line(l); } };
for (const k in CORNER) for (const half of [false, true]) S["ca_corner_" + k + (half ? "_half" : "")] = () => layers("bgra8", 96, 96, r => {
  stripes(r); sheet(r, 16, 16, 64, 64, l => { CORNER[k](l); if (half) l.opacity = 0.5; }); });
// The picture of a window whose own pixels leave the corners clear, as the surface of a program
S.ca_corner_surface = () => {
  library(); const s = surface(0x42475241), t = texture("bgra8", 64, 64, { surface: s, storage: 0 });
  commands(c => pass(c, [[t, "bgra8"]], [{ f: "f_round" }], { clear: [0, 0, 0, 0] }));
  return layers("bgra8", 96, 96, r => { stripes(r); part(r, "CALayer", 16, 16, 64, 64, l => { l.contents = s; }); });
};
// A corner that is in the picture two times: a rounded fill under a rounded clip of the same shape, each a layer of its own
S.ca_corner_twice = () => layers("bgra8", 96, 96, r => { stripes(r);
  const g = part(r, "CALayer", 16, 16, 64, 64, l => { l.cornerRadius = 10; l.masksToBounds = true; }); sheet(g, 0, 0, 64, 64, () => {}); });
// Two windows with a title bar. The one behind comes to the front in a second frame, drawn whole or only where they overlap
function windows(r) {
  r.backgroundColor = colour(0.2, 0.45, 0.6); part(r, "CALayer", 0, 0, 90, 160, l => { l.backgroundColor = colour(0.95, 0.6, 0.2); });
  for (const [x, y, face] of [[20, 50, [0.93, 0.92, 0.9]], [70, 24, [0.16, 0.17, 0.19]]]) {
    const w = part(r, "CALayer", x, y, 100, 80, l => { l.cornerRadius = 10; l.backgroundColor = colour(...face); shade(l); });
    part(w, "CALayer", 0, 0, 100, 80, l => { l.cornerRadius = 10; l.masksToBounds = true; l.backgroundColor = colour(...face); line(l);
      part(l, "CALayer", 0, 60, 100, 20, m => { m.backgroundColor = colour(0.5, 0.5, 0.55); }); });
  }
}
const raise = r => { r.sublayers.objectAtIndex(1).zPosition = 5; };
S.ca_stack = () => layers("bgra8", 192, 160, windows);
S.ca_stack_swap = () => layers("bgra8", 192, 160, windows, [raise]);
S.ca_stack_swap_part = () => layers("bgra8", 192, 160, windows, [raise, [64, 44, 64, 66]]);
// A list with a selected row, on a plain ground and on the blurred ground of a sidebar
const rows = ground => r => {
  r.backgroundColor = colour(0.95, 0.6, 0.2); part(r, "CALayer", 0, 0, 60, 128, l => { l.backgroundColor = colour(0.1, 0.25, 0.8); });
  const box = part(r, ground, 12, 8, 104, 112, l => { l.cornerRadius = 10; l.masksToBounds = true;
    if (ground == "CALayer") l.backgroundColor = colour(0.9, 0.88, 0.8); else l.filters = list(filter("gaussianBlur", { inputRadius: 8 }), filter("colorSaturate", { inputAmount: 1.8 })); });
  for (let i = 0; i < 4; i++) part(box, "CALayer", 6, 6 + i * 26, 92, 22, l => { l.cornerRadius = 5; if (i == 2) l.backgroundColor = colour(0.1, 0.1, 0.1, 0.25);
    part(l, "CALayer", 6, 6, 10, 10, m => { m.backgroundColor = colour(0.1, 0.45, 0.95); }); });
};
S.ca_row = () => layers("bgra8", 128, 128, rows("CALayer"));
S.ca_row_sidebar = () => layers("bgra8", 128, 128, rows("CABackdropLayer"));
// A blur with a tint over a ground that goes from light to dark: the shelf of a Dock, with its line, and without the tint
const shelf = tint => r => {
  part(r, "CAGradientLayer", 0, 0, 192, 96, l => { l.startPoint = $.CGPointMake(0, 0); l.endPoint = $.CGPointMake(1, 0);
    l.colors = $([colour(1, 0.85, 0.5), colour(0.8, 0.3, 0.25), colour(0.12, 0.05, 0.25)].map(c => ObjC.castRefToObject(c))); });
  part(r, "CABackdropLayer", 16, 20, 160, 56, l => { l.cornerRadius = 16; l.masksToBounds = true;
    l.filters = list(filter("gaussianBlur", { inputRadius: 12 }), filter("colorSaturate", { inputAmount: 1.8 }));
    if (tint) part(l, "CALayer", 0, 0, 160, 56, m => { m.backgroundColor = colour(0.96, 0.96, 0.96, 0.4); m.cornerRadius = 16; m.borderWidth = 1; m.borderColor = colour(1, 1, 1, 0.35); }); });
};
for (const f of ["bgra8", "rgba16f"]) { S["ca_shelf_" + f] = () => layers(f, 192, 96, shelf(true)); S["ca_shelf_plain_" + f] = () => layers(f, 192, 96, shelf(false)); }

function run(argv) {
  const out = argv[0], wanted = argv.slice(1), names = Object.keys(S);
  const match = n => !wanted.length || wanted.some(w => (w.endsWith("*") ? n.startsWith(w.slice(0, -1)) : n === w));
  $.NSFileManager.defaultManager.createDirectoryAtPathWithIntermediateDirectoriesAttributesError($(out), true, $(), null);
  const index = $(out + "/index.jsonl"), before = $.NSString.stringWithContentsOfFileEncodingError(index, 4, null);
  const lines = before.isNil() ? [] : before.js.trim().split("\n"), done = lines.map(l => JSON.parse(l).scene);
  const say = o => { lines.push(JSON.stringify(o)); $(lines.join("\n") + "\n").writeToFileAtomicallyEncodingError(index, true, 4, null); };
  const info = $.NSProcessInfo.processInfo.operatingSystemVersion, started = Date.now();
  dev = $.MTLCreateSystemDefaultDevice(); if (dev.isNil()) throw Error("no Metal device");
  if (!lines.length) say({ macos: [info.majorVersion, info.minorVersion, info.patchVersion].join("."), device: dev.name.js, scenes: names.filter(match).length });
  let good = 0, bad = 0;
  for (const name of names.filter(n => match(n) && !done.includes(n))) {
    const at = Date.now(); tries = 0;
    try {
      library(); const p = S[name](), row = p.width * bpp(p.format);
      if (!p.bytes.writeToFileAtomically($(out + "/" + name + ".raw"), true)) throw Error("the file was not written");
      good++; say({ scene: name, format: p.format, width: p.width, height: p.height, row_bytes: row, tries, ms: Date.now() - at });
    } catch (e) { bad++; say({ scene: name, error: String(e.message || e).slice(0, 300), tries, ms: Date.now() - at }); }
    if (failed) break;
  }
  return (failed ? "more" : "end") + ": drawn " + good + ", failed " + bad + ", " + (Date.now() - started) + " ms";
}
