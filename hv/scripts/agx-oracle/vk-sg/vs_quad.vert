#version 450
#extension GL_KHR_shader_subgroup_quad : require
#extension GL_KHR_shader_subgroup_clustered : require
#extension GL_KHR_shader_subgroup_ballot : require
// GZ28x2 (GD26), the quad forms in a vertex program, where they are the
// thread's own: a quad broadcast, a quad swap, a reduction of the quad and
// a ballot of the quad's.
void main() {
    uint v = uint(gl_VertexIndex);
    gl_Position = vec4(float(subgroupQuadBroadcast(v * 2u, 1u)),
                       float(subgroupQuadSwapHorizontal(v + 7u)),
                       float(subgroupClusteredAdd(v + 3u, 4u)),
                       float(subgroupClusteredOr(v << 2, 2u)));
}
