#version 450
#extension GL_ARB_sparse_texture2 : require
// textures 2 samplers 1
// GZ28u: the sparse forms of a sample of a cube at an explicit level, of
// a gather of it, of a sample with explicit gradients, and of a sample of
// a cube array at an explicit level, each with its residency code. The
// directions reach five faces at the pixels of the harness.
layout(set = 0, binding = 0) uniform samplerCube t0;
layout(set = 0, binding = 1) uniform samplerCubeArray t1;
layout(location = 0) out vec4 o;
void main() {
   vec2 p = gl_FragCoord.xy / 32.0 - 1.0;
   vec3 d = vec3(p.x * 2.0, p.y * 1.7, 0.6);
   vec3 e = vec3(d.y * 0.3, d.z, d.x);
   vec3 f = vec3(d.z, d.y, -d.x);
   vec4 a, b, c, g;
   int ca = sparseTextureLodARB(t0, d, 1.0, a);
   int cb = sparseTextureGatherARB(t0, e, b);
   int cc = sparseTextureGradARB(t0, f, vec3(0.05, 0.0, 0.0),
                                 vec3(0.0, 0.05, 0.02), c);
   int cg = sparseTextureLodARB(t1, vec4(d, 1.0), 0.0, g);
   o = vec4(sparseTexelsResidentARB(ca) ? a.x : -1.0,
            sparseTexelsResidentARB(cb) ? b.y : -2.0,
            sparseTexelsResidentARB(cc) ? c.z : -3.0,
            sparseTexelsResidentARB(cg) ? g.w : -4.0);
}
