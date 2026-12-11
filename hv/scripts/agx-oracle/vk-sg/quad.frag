#version 450
#extension GL_KHR_shader_subgroup_quad : require
// GZ28x2: a fragment program with an instruction of the quad, which stays
// refused by name (GX15, MD18: GQ13 O1).
layout(location = 0) out vec4 o;
void main() {
    uint x = uint(gl_FragCoord.x);
    o = vec4(float(subgroupQuadBroadcast(x, 1u)), 0.0, 0.0, 1.0);
}
