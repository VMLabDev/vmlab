#version 460
#extension GL_EXT_nonuniform_qualifier : require
// GZ21, GH12: the arrays that GD18 (rung 2) and GD19 need. Each pixel takes
// its own texture, sampler and storage image, by indices that it reads from
// a buffer, so no index is uniform. The arrays have no size here: the
// descriptor set layout gives it at run time.
layout(set = 0, binding = 0) uniform sampler smp[];
layout(set = 0, binding = 1, std430) readonly buffer Idx { uvec4 idx[256]; };
layout(set = 0, binding = 2, r32ui) uniform readonly uimage2D img[];
layout(set = 0, binding = 3) uniform texture2D tex[];
layout(location = 0) out vec4 c0;
layout(location = 1) out uint c1;
void main() {
    uvec4 i = idx[uint(gl_FragCoord.x) + 16u * uint(gl_FragCoord.y)];
    // Outside the texture: an odd sampler has a white border, an even one
    // clamps to the edge.
    c0 = textureLod(sampler2D(tex[nonuniformEXT(i.x)], smp[nonuniformEXT(i.y)]), vec2(1.5, 0.5), 0.0);
    c1 = imageLoad(img[nonuniformEXT(i.z)], ivec2(0)).x;
}
