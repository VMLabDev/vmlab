#version 450
#extension GL_EXT_nonuniform_qualifier : require
// textures 0 samplers 1 computed 1
// One of 64 sampled images, picked as in pick.frag, through the one
// sampler of binding 3.
layout(set = 0, binding = 3) uniform sampler smp;
layout(set = 0, binding = 6) uniform texture2D imgs[64];
layout(set = 0, binding = 5) readonly buffer Pick { uint pick[]; };
layout(location = 0) out vec4 o;
void main() {
    uvec2 b = uvec2(gl_FragCoord.xy) / 8u;
    uint i = pick[b.y * 8u + b.x] & 63u;
    o = texture(sampler2D(imgs[nonuniformEXT(i)], smp), gl_FragCoord.xy / 64.0);
}
