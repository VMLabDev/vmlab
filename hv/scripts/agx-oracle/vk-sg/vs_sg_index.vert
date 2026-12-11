#version 450
#extension GL_KHR_shader_subgroup_basic : require
#extension GL_KHR_shader_subgroup_ballot : require
// GZ28x2 (GD26), the row of thread_index_in_simdgroup in a vertex program.
void main() {
    uint id = gl_SubgroupInvocationID + uint(gl_VertexIndex);
    gl_Position = vec4(float(id), float(gl_SubgroupEqMask.x), float(gl_SubgroupLtMask.x),
                       float(gl_SubgroupGeMask.x & 0xffffu));
}
