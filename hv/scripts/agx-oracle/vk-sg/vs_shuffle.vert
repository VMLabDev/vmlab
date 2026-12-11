#version 450
#extension GL_KHR_shader_subgroup_ballot : require
#extension GL_KHR_shader_subgroup_shuffle : require
// GZ28x2 (GD26), the shuffles in a vertex program.
void main() {
    uint v = uint(gl_VertexIndex);
    gl_Position = vec4(float(subgroupShuffle(v * 2u, (v + 1u) & 31u)),
                       float(subgroupBroadcastFirst(v + 4u)), float(subgroupBroadcast(v * 5u, 7u)),
                       float(subgroupShuffleXor(v + 9u, 2u)));
}
