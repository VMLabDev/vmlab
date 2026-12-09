#version 450
#extension GL_ARB_sparse_texture2 : require
// textures 1 samplers 1
// GZ27b: the sparse forms of a sample at an explicit level and of a
// fetch, each with its residency code (sparseTextureARB-style).
layout(set = 0, binding = 0) uniform sampler2D t0;
layout(location = 0) out vec4 o;
void main() {
   vec4 a, b;
   int ca = sparseTextureLodARB(t0, gl_FragCoord.xy / 64.0, 1.0, a);
   int cb = sparseTexelFetchARB(t0, ivec2(gl_FragCoord.xy), 0, b);
   o = vec4(sparseTexelsResidentARB(ca) ? a.x : -1.0,
            sparseTexelsResidentARB(cb) ? b.y : -2.0, a.z, b.w);
}
