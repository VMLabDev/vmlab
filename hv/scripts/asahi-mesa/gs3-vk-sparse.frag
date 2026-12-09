#version 450
#extension GL_ARB_sparse_texture2 : require
// The sampling frame of `gs3-vk sparse` (asahi GZ27c, ours): every pixel
// reads its own texel of the sparse image of 256 by 256, the left half by
// the sparse form of a fetch and the right half by the sparse form of a
// sample at level 0 through a nearest sampler, and writes the texel's
// colour with its residency in alpha: 1 resident, 0 not.
layout(set = 0, binding = 0) uniform sampler2D t;
layout(location = 0) out vec4 o;
void main() {
    ivec2 c = ivec2(gl_FragCoord.xy);
    vec4 a, b;
    int ca = sparseTexelFetchARB(t, c, 0, a);
    int cb = sparseTextureLodARB(t, (vec2(c) + 0.5) / 256.0, 0.0, b);
    bool left = c.x < 128;
    vec4 texel = left ? a : b;
    bool resident = sparseTexelsResidentARB(left ? ca : cb);
    o = vec4(texel.rgb, resident ? 1.0 : 0.0);
}
