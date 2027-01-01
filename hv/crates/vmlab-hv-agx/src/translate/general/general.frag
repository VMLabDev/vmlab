// The general shader (cards #3699 and #3736): one shader, built in advance, that
// runs the records of a guest fragment program (`general.rs`). The threads of a
// subgroup are at the same instruction at all times, as those of a SIMD group of
// the M1 are: a thread that is not active waits. `forms.rs` writes the
// declarations in the place of the line INTERFACE. With VERTEX it is a vertex
// shader (card #3851), whose threads run each by itself.
#version 460
#extension GL_EXT_buffer_reference : require
#extension GL_EXT_buffer_reference_uvec2 : require
#extension GL_EXT_scalar_block_layout : require
#extension GL_EXT_shader_explicit_arithmetic_types : require
#extension GL_EXT_shader_atomic_int64 : require
#extension GL_EXT_samplerless_texture_functions : require
#extension GL_EXT_nonuniform_qualifier : require
#extension GL_EXT_spirv_intrinsics : require
#extension GL_EXT_control_flow_attributes : require
#extension GL_KHR_shader_subgroup_vote : require
#extension GL_KHR_shader_subgroup_quad : require
spirv_execution_mode(extensions=["SPV_KHR_float_controls"],capabilities=[4466],4461,16);
spirv_execution_mode(extensions=["SPV_KHR_float_controls"],capabilities=[4466],4461,32);
spirv_execution_mode(extensions=["SPV_KHR_float_controls"],capabilities=[4464],4459,16);
spirv_execution_mode(extensions=["SPV_KHR_float_controls"],capabilities=[4467],4462,16);
INTERFACE

layout(set=SET,binding=0,scalar) uniform Words { uint w[UNIFORM_WORDS]; } ubo;
layout(set=SET,binding=RECORDS,scalar) readonly buffer Records { uvec4 r[]; } rec;
layout(push_constant,scalar) uniform Push { uint64_t table, zero, keys, probe, budget, status; } push;
layout(buffer_reference,scalar,buffer_reference_align=4) buffer U1 { volatile uint v; };
layout(buffer_reference,scalar,buffer_reference_align=4) buffer U3 { volatile uvec3 v; };
layout(buffer_reference,scalar,buffer_reference_align=4) buffer U4 { volatile uvec4 v; };
layout(buffer_reference,scalar,buffer_reference_align=8) buffer L1 { volatile uint64_t v; };
layout(buffer_reference,scalar,buffer_reference_align=8) readonly buffer K1 { uint64_t v; };

uint R[64];      // the registers
uint P[256];     // the uniforms that the program writes
uint S[64];      // the stack
uint64_t K[4];   // the keys that the preamble keeps
#ifdef VERTEX
vec4 place;      // the position
float V[INPUTS]; // the varyings, by their place
#else
uvec4 T[8];      // the tile, by render target
#endif
bool ex;         // whether this thread is active
uint64_t steps;
uint reported;
uint64_t pageKey, pageAt;
bool pageMaps;

// --- registers -----------------------------------------------------------
uint word(uint k, uint at) {
    if (k == 1u) return R[at];
    if (k == 2u) return ubo.w[16u + at];
    return P[at];
}
uint raw(uint o) {
    uint v = o & 0xffffu, k = (o >> 16) & 3u;
    if (k == 0u) return v;
    uint x = word(k, v >> 1);
    if (((o >> 18) & 3u) == 0u) {
        x = (x >> ((v & 1u) * 16u)) & 0xffffu;
        if ((o & (1u << 23)) != 0u) x = uint(int(x << 16) >> 16);
    }
    return x;
}
uint64_t wide(uint o) {
    uint k = (o >> 16) & 3u;
    if (k != 0u && ((o >> 18) & 3u) == 2u) {
        uint at = (o & 0xffffu) >> 1;
        return packUint2x32(uvec2(word(k, at), word(k, at + 1u)));
    }
    uint v = raw(o);
    return (o & (1u << 23)) != 0u ? uint64_t(int64_t(int(v))) : uint64_t(v);
}
void put(uint o, uint v) {
    uint h = o & 0xffffu, at = h >> 1;
    bool reg = ((o >> 16) & 3u) == 1u;
    if (((o >> 18) & 3u) == 0u) {
        uint sh = (h & 1u) * 16u;
        uint old = reg ? R[at] : P[at];
        v = (old & ~(0xffffu << sh)) | ((v & 0xffffu) << sh);
    }
    if (reg) R[at] = v; else P[at] = v;
}
float clamped(float f) { return f > 0.0 ? (f < 1.0 ? f : 1.0) : 0.0; }
float halfOf(uint v) { return float(uint16BitsToFloat16(uint16_t(v))); }
uint toHalf(float f) { return uint(float16BitsToUint16(float16_t(f))); }
float flt(uint o, uint v) {
    float f = ((o >> 18) & 3u) == 0u ? halfOf(v) : uintBitsToFloat(v);
    if ((o & (7u << 20)) != 0u) {
        if ((o & (1u << 20)) != 0u) f = abs(f);
        if ((o & (1u << 21)) != 0u) f = -f;
        if ((o & (1u << 22)) != 0u) f = clamped(f);
    }
    return f;
}

// --- memory: the page table and the bounds are those of the translator ----
void walk(uint64_t va) {
    uint64_t key = va >> 14;
    if (key == pageKey) return;
    pageKey = key;
    bool inside = uint(va >> 32) < 128u;
    uint64_t second = K1(push.table + uint64_t(uint(va >> 22) & (8u * 16383u))).v;
    bool mapped = inside && second != 0ul;
    uint64_t entry = mapped ? second + uint64_t((uint(va) >> 11) & (8u * 2047u)) : push.zero;
    uint64_t page = K1(entry).v;
    pageMaps = mapped && page != 0ul;
    pageAt = page;
}
uint readWord(uint64_t va) {
    walk(va);
    return U1(pageMaps ? pageAt + uint64_t(uint(va) & 16383u) : push.zero).v;
}
// Four words from any address on, each 0 where nothing maps.
uvec4 readSpan(uint64_t va, uint bytes) {
    uint low = uint(va) & 3u, sh = low * 8u;
    uint64_t at = va & ~3ul;
    uint off = uint(at) & 16383u;
    uvec4 a; uint e = 0u;
    if (off <= 16384u - 20u) {
        walk(at);
        uint64_t from = pageMaps ? pageAt + uint64_t(off) : push.zero;
        a = U4(from).v;
        if (low != 0u && pageMaps) e = U1(from + 16ul).v;
    } else {
        a = uvec4(0);
        uint n = (low + bytes + 3u) >> 2;
        [[dont_unroll]] for (uint i = 0u; i < n; i++) {
            uint v = readWord(at + uint64_t(4u * i));
            if (i < 4u) a[i] = v; else e = v;
        }
    }
    if (low == 0u) return a;
    return (a >> sh) | (uvec4(a.yzw, e) << (32u - sh));
}

// --- the status of the draw ------------------------------------------------
void overrun(uint what) {
    R[0] = (R[0] & 0xffff0000u) | 0x4000u;
    ex = false;
    if (what != 0u && push.status != 0ul) U1(push.status).v = what;
}
void callStatus(uint to) {
    if (push.status != 0ul) U1(push.status + 32ul).v = to | 1u;
}
// The steps of a pass of a loop, against the bounds of the draw (`count_steps`
// and `render_over` of the translator).
void count(uint n) {
    uint64_t before = steps;
    steps += uint64_t(n);
    bool over = steps > push.budget;
    uint from = uint(before >> 8), to = uint(steps >> 8), differ = from ^ to;
    if ((differ > from || differ >= 16u) && push.status != 0ul) {
        uint chunks = to - reported;
        reported = to;
        uint had = atomicAdd(U1(push.status + 4ul).v, chunks);
        uint sum = had + chunks;
        bool wrapped = sum < had;
        if (wrapped) atomicAdd(U1(push.status + 12ul).v, 1u);
        uvec3 l = U3(push.status + 8ul).v;
        if (to > l.z) atomicMax(U1(push.status + 16ul).v, to);
        over = over || wrapped || l.y != 0u || sum > l.x;
    }
    if (over) overrun(1u);
}

// --- the keys of textures ----------------------------------------------------
void putKey(uint64_t key) {
    uint h = uint(key >> 3) ^ uint(key >> 35);
    h = (h * 0x9e3779b1u) >> 19;
    [[dont_unroll]] for (uint t = 0u; t < 8u; t++) {
        uint64_t at = push.probe + 8ul + uint64_t(8u * ((h + t) & 8191u));
        if (L1(at).v == key) return;
        uint64_t old = atomicCompSwap(L1(at).v, 0ul, key);
        if (old == 0ul || old == key) return;
    }
    atomicAdd(U1(push.probe + 4ul).v, 1u);
}
uint64_t keyOf(uint64_t base, uint off) {
    return (base + uint64_t(off)) | (uint64_t(off & 0x80000000u) << 31);
}

// --- varyings ------------------------------------------------------------------
vec2 cut(float a) {
    float hi = uintBitsToFloat(floatBitsToUint(a) & ~0xfffu);
    precise float lo = a - hi;
    return vec2(hi, lo);
}
vec4 product(float a, float b) {
    vec2 x = cut(a), y = cut(b);
    precise vec4 p = x.xxyy * y.xyxy;
    return p;
}
vec2 twoSum(float a, float b) {
    precise float s = a + b;
    precise float bb = s - a;
    precise float aa = s - bb;
    precise float da = a - aa;
    precise float db = b - bb;
    precise float e = da + db;
    return vec2(s, e);
}
vec2 add(vec2 s, float t) {
    vec2 n = twoSum(s.x, t);
    precise float r = s.y + n.y;
    return vec2(n.x, r);
}
vec2 add4(vec2 s, vec4 t) { return add(add(add(add(s, t.x), t.y), t.z), t.w); }
#ifndef VERTEX
float varyingOf(uint n, uint plane_) {
    float h = host(n);
    if (plane_ == 0u) return h;
    vec4 c = plane(0u), p = plane(plane_);
    precise vec2 t = floor(gl_FragCoord.xy / 32.0) * 32.0;
    precise vec2 d = t - c.xy;
    precise vec2 in_ = gl_FragCoord.xy - t;
    precise vec2 left = ((unpackHalf2x16(floatBitsToUint(p.w)) - 2.0) * (1.0 / 16777216.0)) * p.xy;
    precise vec2 rest = left * d;
    vec2 s = add(add4(vec2(p.z, 0.0), product(p.x, d.x)), rest.x);
    s = add(add4(s, product(p.y, d.y)), rest.y);
    precise float start = s.x + s.y;
    s = add4(add4(vec2(start, 0.0), product(p.x, in_.x)), product(p.y, in_.y));
    s = twoSum(s.x, s.y);
    bool past = (s.x > 0.0 && s.y < 0.0) || (s.x < 0.0 && s.y > 0.0);
    float v = uintBitsToFloat(floatBitsToUint(s.x) - (past ? 1u : 0u));
    return c.z != 0.0 ? v : h;
}
#endif

float power(float x, float y, float z) {
    uint xb = floatBitsToUint(x), yb = floatBitsToUint(y);
    uint xs = xb & 0x7fffffffu, ys = yb & 0x7fffffffu;
    if (xb == 0x3f800000u || ys < 0x00800000u || (xb == 0xbf800000u && ys == 0x7f800000u)) return 1.0;
    bool xnan = xs > 0x7f800000u;
    if (yb == 0x3f800000u && !xnan) return x;
    if (xb >= 0x80000000u && !xnan) {
        bool whole = floor(y) == y, even = floor(y * 0.5) == y * 0.5;
        if (!whole && ys < 0x7f800000u && xs >= 0x00800000u && xs < 0x7f800000u) return uintBitsToFloat(0x7fc00000u);
        if (whole && !even) return -z;
    }
    return z;
}
bool cmpF(uint c, float a, float b) {
    bool r;
    switch (c & 7u) {
    case 0u: r = a == b; break;
    case 1u: r = a < b; break;
    case 2u: r = a > b; break;
    case 3u: r = isnan(b) || a < b; break;
    case 4u: r = isnan(b) || a > b; break;
    case 5u: r = a >= b; break;
    default: r = a <= b; break;
    }
    return r != ((c & 8u) != 0u);
}
bool cmpI(uint c, uint a, uint b, bool sign) {
    if (sign) { a ^= 0x80000000u; b ^= 0x80000000u; }
    uint k = c & 7u;
    bool r = k == 0u ? a == b : (k == 1u ? a < b : a > b);
    return r != ((c & 8u) != 0u);
}

#if !defined(PROBE) && !defined(VERTEX)
// The texel of the image that holds `key`, and zero where none does.
uint find(uint64_t key, out bool hit) {
    uint at = 0u;
    [[dont_unroll]] for (uint h = ubo.w[7] >> 1; h > 0u; h >>= 1)
        if (K1(push.keys + uint64_t(8u * (at + h))).v <= key) at += h;
    hit = K1(push.keys + uint64_t(8u * at)).v == key && at < ubo.w[8];
    return hit ? at : 0u;
}
// The element of the array of samplers that a sample takes: by its number, or
// by the handle in a 16-bit register (`Tx::heap_sampler` of the translator).
uint samplerOf(uint w) {
    if ((w & 256u) == 0u) return w & 255u;
    uint h = raw((w & 255u) | (1u << 16)), heap = ubo.w[11];
    if (h < ubo.w[12]) return heap + h;
    return min(h - ((w & 512u) != 0u ? 0u : 28u), heap - 1u);
}
vec4 texel(uint i, uint j, bool level, vec2 c, vec2 dx, vec2 dy, float lod) {
    return level ? textureLod(nonuniformEXT(sampler2D(tb[i], smp[j])), c, lod)
        : textureGrad(nonuniformEXT(sampler2D(tb[i], smp[j])), c, dx, dy);
}
#endif

uint stackHalf(uint h) { return (S[h >> 1] >> ((h & 1u) * 16u)) & 0xffffu; }
void stackPut(uint h, uint v) {
    uint sh = (h & 1u) * 16u;
    S[h >> 1] = (S[h >> 1] & ~(0xffffu << sh)) | ((v & 0xffffu) << sh);
}

// Whether any thread is active, a helper of a quad too. A vote of the subgroup
// alone leaves the helpers out, so that a branch which only a helper takes was
// jumped over, and the gradients of its quad were wrong.
bool anyThread() {
#ifdef VERTEX
    return ex;
#else
    uint e = ex ? 1u : 0u;
    e |= subgroupQuadSwapHorizontal(e);
    e |= subgroupQuadSwapVertical(e);
    return subgroupAny(e != 0u);
#endif
}

#ifdef VERTEX
// The position as the draw's `Cull` word takes it (`Tx::position_form` of the
// translator).
vec4 formed(vec4 p) {
    bool screen = ubo.w[14] != 0u;
    if (ubo.w[13] != 0u) {
        float least = uintBitsToFloat(ubo.w[13]);
        if (p.w < least && (screen || p.w >= 0.0)) p.w = least;
    }
    if (screen) {
        precise float scale = 2.0 / float(ubo.w[14]);
        p.w = p.w > 0.0 ? p.w : 1.0;
        precise vec2 a = p.xy * scale;
        precise vec2 b = a - 1.0;
        precise vec3 c = vec3(b, p.z) * p.w;
        p.xyz = c;
    }
    return p;
}
#endif

void main() {
    TILE_START
    [[dont_unroll]] for (uint i = ubo.w[15]; i < ubo.w[0]; i++) P[i] = ubo.w[16u + i];
    steps = 0ul; reported = 0u; pageKey = ~0ul; pageAt = 0ul; pageMaps = false;
    ex = true;
    R[0] = 0u;
#ifdef PROBE
    uint quads = ubo.w[ubo.w[9]];
    uvec2 q = uvec2(gl_FragCoord.xy) >> ((quads >> 8) + 1u);
    if (((q.x + 3u * q.y) & (quads & 0xffu)) != 0u) return;
#endif
    uint pc = 0u, n = 0u;
    uint limit = ubo.w[10];
    [[dont_unroll]] for (;;) {
        uvec4 A = rec.r[2u * pc], B = rec.r[2u * pc + 1u];
        pc++;
        if (++n > limit) { if (ex) overrun(1u); break; }
        uint w0 = A.x, op = w0 & 0xffu, nsrc = w0 >> 28, c4 = (w0 >> 12) & 15u, mask = (w0 >> 20) & 15u;
        uint a = 0u, b = 0u, c = 0u, d = 0u;
        if (nsrc > 0u) a = raw(A.z);
        if (nsrc > 1u) b = raw(A.w);
        if (nsrc > 2u) c = raw(B.x);
        if (nsrc > 3u) d = raw(B.y);
        uint r = 0u;
        float f = 0.0;
        switch (op >> 3) {
        case 0u: { // the sums and products
            float x = flt(A.z, a), y = flt(A.w, b);
            switch (op) {
            case 0u: f = x + y; break;
            case 1u: f = x * y; break;
            case 2u: f = fma(x, y, flt(B.x, c)); break;
            case 3u: f = float(fma(float16_t(x), float16_t(y), float16_t(flt(B.x, c)))); break;
            case 4u: f = uintBitsToFloat(floatBitsToUint(x * y) & ~1u); break;
            default: f = power(x, y, flt(B.x, c)); break;
            }
            break;
        }
        case 1u: {
            float x = flt(A.z, a);
            switch (op) {
            case 8u: f = 1.0 / x; break;
            case 9u: f = inversesqrt(x); break;
            case 10u: f = x == 0.0 ? 0.0 : (x == uintBitsToFloat(0x7f800000u) ? x : inversesqrt(x)); break;
            case 11u: f = exp2(x); break;
            case 12u: f = log2(x); break;
            case 13u: f = floor(x); break;
            case 14u: f = trunc(x); break;
#ifndef VERTEX
            default: { float dx = dFdx(x), dy = dFdy(x); f = B.z == 0u ? dx : dy; break; }
#endif
            }
            break;
        }
        case 2u:
            switch (op) {
            case 16u: r = cmpF(c4, flt(A.z, a), flt(A.w, b)) ? c : d; break;
            case 17u: r = cmpI(c4, a, b, (A.z & (1u << 23)) != 0u) ? c : d; break;
            case 18u: r = a; break;
            case 19u: r = B.z; break;
            case 20u:
                switch (B.z) {
                case 0u: r = a & b; break;
                case 1u: r = a & ~b; break;
                case 2u: r = ~a & b; break;
                case 3u: r = a | b; break;
                default: r = a ^ b; break;
                }
                break;
#ifndef VERTEX
            case 21u:
                r = B.z == 0u ? uint(gl_FragCoord.x) : (B.z == 1u ? uint(gl_FragCoord.y) : (gl_FrontFacing ? 0u : 1u));
                break;
#endif
            case 22u: r = ubo.w[B.z]; break;
            default: // halves into uniforms
                [[dont_unroll]] for (uint i = 0u; i < B.z; i++) {
                    uint v = raw(A.z + i);
                    if (ex) put(A.y + i, v);
                }
                break;
            }
            break;
        case 3u: {
            uint v = R[0] & 0xffffu, w = v;
            switch (op) {
            case 24u: {
                bool t = (w0 & (1u << 16)) != 0u ? cmpF(c4, flt(A.z, a), flt(A.w, b))
                    : cmpI(c4, a, B.w != 0u ? ubo.w[B.w] : b, (A.z & (1u << 23)) != 0u);
                uint kind = (w0 >> 17) & 3u;
                if (kind == 0u) w = v != 0u ? v + B.z : (t ? v : 1u);
                else if (kind == 1u) w = v == 0u ? B.z : (v == 1u ? (t ? 0u : 1u) : v);
                else w = v < B.z ? (t ? 0u : B.z) : v;
                break;
            }
            case 25u: if (!anyThread()) pc = B.z; break;
            case 26u:
                if (ex) count(B.w);
                w = R[0] & 0xffffu;
                if (anyThread()) pc = B.z;
                break;
            case 27u: w = v >= B.z ? v - B.z : 0u; break;
            case 28u: if (ex) w = 0x8000u; break;
            case 29u: break;
#ifndef VERTEX
            case 30u: { // a call through a register: the functions of the neighbours
                if (B.z == 0u) break;
#ifdef PROBE
                if (ex) putKey(uint64_t(a) | (1ul << 61));
#endif
                uint own = ex && (a & 1u) == 0u ? a | 1u : 0u;
                uint o0 = subgroupQuadSwapHorizontal(own), o1 = subgroupQuadSwapVertical(own), o2 = subgroupQuadSwapDiagonal(own);
                [[dont_unroll]] for (uint k = 0u; k < 3u; k++) {
                    uint o = k == 0u ? o0 : (k == 1u ? o1 : o2);
                    if (o == 0u || o == own) continue;
#ifdef PROBE
                    putKey(uint64_t(o ^ 1u) | (1ul << 61));
#else
                    bool made = false;
                    [[dont_unroll]] for (uint m = ubo.w[6], j = 0u; m != 0u; m >>= 1, j++)
                        if ((m & 1u) != 0u && ubo.w[ubo.w[5] + j] == (o ^ 1u)) made = true;
                    if (!made && (ubo.w[4] & 2u) != 0u) callStatus(o ^ 1u);
#endif
                }
                break;
            }
#endif
            default:
#ifndef VERTEX
                if (ex) {
#ifdef PROBE
                    putKey(uint64_t(a) | (1ul << 61) | (1ul << 32));
#else
                    if ((ubo.w[4] & 2u) != 0u) callStatus(a);
#endif
                    w = 0x4000u;
                }
#endif
                break;
            }
            if (op == 29u) {
                if (B.z != 0u) break;
                w = 0u; // the main part begins
#ifdef VERTEX
                R[5] = uint(gl_VertexIndex);
                R[6] = uint(gl_InstanceIndex);
#endif
            }
            if (op != 25u && op != 30u) {
                R[0] = (R[0] & 0xffff0000u) | (w & 0xffffu);
                ex = (w & 0xffffu) == 0u;
            }
            break;
        }
        case 4u:
            switch (op) {
            case 32u: {
                uint t = (w0 >> 16) & 7u;
                uint x = (B.z & 4u) != 0u ? 0u - c : c;
                r = ((B.z & 1u) != 0u ? a * b : a) + (x << t);
                break;
            }
            case 33u: {
                uint64_t v = wide(A.z);
                if ((B.z & 1u) != 0u) v *= wide(A.w);
                if ((B.z & 2u) != 0u) {
                    uint64_t x = wide(B.x);
                    if ((B.z & 4u) != 0u) x = 0ul - x;
                    v += x << ((w0 >> 16) & 7u);
                }
                if (ex) {
                    uvec2 u = unpackUint2x32(v);
                    if (((A.y >> 18) & 3u) == 2u) {
                        put((A.y & ~(3u << 18)) | (1u << 18), u.x);
                        put(((A.y & ~(3u << 18)) | (1u << 18)) + 2u, u.y);
                    } else put(A.y, u.x);
                }
                break;
            }
            case 34u: {
                uint v = a;
                if ((B.z & 2u) != 0u) v = (B.z & 1u) != 0u ? uint(int(v << 16) >> 16) : v & 0xffffu;
                f = (B.z & 1u) != 0u ? float(int(v)) : float(v);
                break;
            }
            case 35u: {
                float x = ((A.z >> 18) & 3u) == 0u ? halfOf(a) : uintBitsToFloat(a);
                x = (B.z & 4u) != 0u ? roundEven(x) : trunc(x);
                bool sign = (B.z & 1u) != 0u, small = (B.z & 2u) != 0u;
                float top = sign ? (small ? 32768.0 : 2147483648.0) : (small ? 65536.0 : 4294967296.0);
                uint hi = sign ? (small ? 32767u : 0x7fffffffu) : (small ? 65535u : 0xffffffffu);
                uint lo = sign ? ~hi : 0u;
                if (isnan(x)) r = 0u;
                else if (x <= (sign ? -top : 0.0)) r = lo;
                else if (x >= top) r = hi;
                else r = sign ? uint(int(x)) : uint(x);
                break;
            }
            case 36u: { // the field of b from c on, into a
                uint s = c & 0x7fu;
                uint v = s < 32u ? b >> s : 0u;
                r = (a & ~B.w) | (v & B.w);
                break;
            }
            case 37u: {
                uint s = c & 0x7fu;
                r = s < 64u ? uint(packUint2x32(uvec2(a, b)) >> s) & B.w : 0u;
                break;
            }
            case 38u: {
                uint s = c & 0x7fu;
                r = s < 32u ? (b & B.w) << s : 0u;
                break;
            }
            default: r = uint(int(b) >> min(c & 0x7fu, 31u)); break;
            }
            break;
        case 5u:
            switch (op) {
            case 40u: {
                uint64_t index = B.w == 0u ? uint64_t(int64_t(int(B.z)))
                    : (B.w == 2u ? uint64_t(int64_t(int(raw(A.w)))) : uint64_t(raw(A.w)));
                uint from = uint(findLSB(mask)), size = 1u << c4;
                uint64_t va = wide(A.z) + (index << ((w0 >> 16) & 15u)) + uint64_t(from << c4);
                uint bytes = (uint(findMSB(mask)) + 1u - from) << c4;
                if (ex) {
                    uvec4 s = readSpan(va, bytes);
                    uint o = A.y, step_ = ((o >> 18) & 3u) + 1u;
                    [[dont_unroll]] for (uint i = from; i < 4u; i++) {
                        if ((mask & (1u << i)) == 0u) continue;
                        uint at = (i - from) << c4;
                        uint v = s[at >> 2] >> ((at & 3u) * 8u);
                        if (c4 == 0u) v &= 0xffu; else if (c4 == 1u) v &= 0xffffu;
                        put(o, v);
                        o += step_;
                    }
                }
                break;
            }
#ifndef VERTEX
            case 41u: {
                uint at = (A.w & 0xffffu) >> 1;
                vec2 uv = uintBitsToFloat(uvec2(R[at], R[at + 1u]));
                vec2 dx = dFdx(uv), dy = dFdy(uv);
                uint64_t key = (B.x & 0x80000000u) != 0u ? K[B.x & 3u] : keyOf(wide(B.y), raw(B.x));
                key |= uint64_t(B.z) << 40;
                vec4 t = vec4(0);
#ifdef PROBE
                if (ex) putKey(key);
#else
                float lod = 0.0;
                bool level = c4 >= 2u;
                if (c4 == 2u) lod = halfOf(raw(A.z));
                else if (c4 == 1u) { float k = exp2(halfOf(raw(A.z))); dx *= k; dy *= k; }
                if (ex) {
                    bool hit;
                    uint i = find(key, hit);
                    if (hit) {
                        t = texel(i, samplerOf(B.w), level, uv, dx, dy, lod);
                    } else {
                        atomicAdd(U1(push.probe).v, 1u);
                        putKey(key);
                    }
                }
#endif
                if (ex) {
                    uint o = A.y;
                    bool small = ((o >> 18) & 3u) == 0u;
                    [[dont_unroll]] for (uint i = 0u; i < 4u; i++) {
                        if ((mask & (1u << i)) == 0u) continue;
                        put(o, small ? packHalf2x16(vec2(t[i], 0.0)) : floatBitsToUint(t[i]));
                        o += small ? 1u : 2u;
                    }
                }
                break;
            }
            case 42u: {
                uint o = A.y;
                bool small = ((o >> 18) & 3u) == 0u;
                [[dont_unroll]] for (uint i = 0u; i < ((w0 >> 20) & 7u); i++) {
                    float v = varyingOf((B.z >> (8u * i)) & 255u, (B.w >> (8u * i)) & 255u);
                    if ((w0 & 256u) != 0u) v = clamped(v);
                    if (ex) put(o, small ? packHalf2x16(vec2(v, 0.0)) : floatBitsToUint(v));
                    o += small ? 1u : 2u;
                }
                break;
            }
            case 43u: {
                uint o = A.y;
                bool small = ((o >> 18) & 3u) == 0u;
                uvec4 t = T[B.z];
                [[dont_unroll]] for (uint i = 0u; i < 4u; i++) {
                    if ((mask & (1u << i)) == 0u) continue;
                    if (ex) put(o, small ? packHalf2x16(vec2(uintBitsToFloat(t[i]), 0.0)) : t[i]);
                    o += small ? 1u : 2u;
                }
                break;
            }
            case 44u: {
                uint o = A.z;
                bool small = ((o >> 18) & 3u) == 0u;
#ifndef PROBE
                [[dont_unroll]] for (uint i = 0u; i < 4u; i++) {
                    if ((mask & (1u << i)) == 0u) continue;
                    uint v = raw(o);
                    if (small) v = floatBitsToUint(unpackHalf2x16(v).x);
                    if (ex) T[B.z][i] = v;
                    o += small ? 1u : 2u;
                }
#endif
                break;
            }
#endif
            case 45u:
            case 46u: {
                uint o = A.z, h = (B.w != 0u ? raw(A.w) + B.z : B.z) >> 1, top = ubo.w[3];
                if (ex) [[dont_unroll]] for (uint i = 0u; i < 4u; i++) {
                    if ((mask & (1u << i)) == 0u) break;
                    bool in_ = h + (c4 - 1u) < top && h < top;
                    if (op == 45u) {
                        uint v = 0u;
                        if (in_) { v = stackHalf(h); if (c4 == 2u) v |= stackHalf(h + 1u) << 16; }
                        put(o, v);
                    } else if (in_) {
                        uint v = raw(o);
                        stackPut(h, v);
                        if (c4 == 2u) stackPut(h + 1u, v >> 16);
                    }
                    h += c4;
                    o += ((o >> 18) & 3u) + 1u;
                }
                break;
            }
            default:
                if (ex) K[A.y] = keyOf(wide(A.z), raw(A.w));
                break;
            }
            break;
        default:
#ifdef VERTEX
            if (op == 49u) { // a word of the varyings
                if (!ex) break;
                if (B.z < 4u) place[B.z] = uintBitsToFloat(a);
                else if (B.w == 0u) V[B.z - 4u] = uintBitsToFloat(a);
                else {
                    V[B.z - 4u] = halfOf(a & 0xffffu);
                    V[B.w - 1u] = halfOf(a >> 16);
                }
                break;
            }
#endif
            memoryBarrierBuffer();
            break;
        }
        if (op == 29u && B.z != 0u) break;
        if ((w0 & (3u << 24)) != 0u) {
            if ((w0 & (1u << 25)) != 0u) {
                bool small = ((A.y >> 18) & 3u) == 0u;
                if (!small && (w0 & (1u << 26)) == 0u) {
                    uint u = floatBitsToUint(f);
                    if ((u & 0x7f800000u) == 0u) f = uintBitsToFloat(u & 0x80000000u);
                }
                if ((w0 & 256u) != 0u) f = clamped(f);
                r = small ? toHalf(f) : floatBitsToUint(f);
            }
            if (ex) put(A.y, r);
        }
    }
    TILE_END
}
