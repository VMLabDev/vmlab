#version 450
#extension GL_KHR_shader_subgroup_ballot : require
// GZ28x (GD26): the count of a ballot of `true` in a vertex program, into
// the z of the position, taken straight as in count.frag.
void main() {
    vec2 p = vec2(float(gl_VertexIndex & 1), float(gl_VertexIndex >> 1));
    uint n = subgroupBallotBitCount(subgroupBallot(true));
    gl_Position = vec4(p * 2.0 - 1.0, float(n) * 0.5, 1.0);
}
