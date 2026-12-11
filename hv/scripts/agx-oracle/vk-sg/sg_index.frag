#version 450
#extension GL_KHR_shader_subgroup_basic : require
#extension GL_KHR_shader_subgroup_ballot : require
// GZ28x2 (GD26), the row of thread_index_in_simdgroup: the thread's index
// in its subgroup and the masks Mesa makes from it, in a fragment program.
layout(location = 0) out vec4 o;
void main() {
    uint id = gl_SubgroupInvocationID;
    o = vec4(float(id), float(gl_SubgroupEqMask.x), float(gl_SubgroupLtMask.x),
             float(gl_SubgroupGtMask.x & 0xffffu));
}
