#version 450
#extension GL_EXT_nonuniform_qualifier : require
// textures 0 samplers 0 computed 1
// One of 64 combined image samplers, picked for each 8 by 8 block of
// pixels by a value from a storage buffer (GZ24, rung 2 of GD18).
layout(set = 0, binding = 4) uniform sampler2D ts[64];
layout(set = 0, binding = 5) readonly buffer Pick { uint pick[]; };
layout(location = 0) out vec4 o;
void main() {
    uvec2 b = uvec2(gl_FragCoord.xy) / 8u;
    uint i = pick[b.y * 8u + b.x] & 63u;
    o = texture(ts[nonuniformEXT(i)], gl_FragCoord.xy / 64.0);
}
