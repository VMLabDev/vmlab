#version 450
#extension GL_KHR_shader_subgroup_ballot : require
#extension GL_KHR_shader_subgroup_vote : require
// GZ28x2 (GD26), the ballots and the votes in a vertex program.
void main() {
    uint v = uint(gl_VertexIndex);
    uvec4 b = subgroupBallot((v & 1u) == 1u);
    bool all_ = subgroupAll(v > 1u);
    bool any_ = subgroupAny(v == 2u);
    uvec4 c = subgroupBallot(v != 3u);
    gl_Position = vec4(float(b.x), float(uint(all_)), float(uint(any_)), float(c.x));
}
