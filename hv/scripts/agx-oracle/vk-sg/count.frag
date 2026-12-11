#version 450
#extension GL_KHR_shader_subgroup_ballot : require
// GZ28x (GD26): the count of a ballot of `true`, which Mesa writes as
// total_active_threads_in_simdgroup, in a fragment program. In a branch
// Mesa writes a ballot of the branch's condition instead, which stays
// refused in a fragment program, so the count is taken straight.
layout(location = 0) out vec4 o;
void main() {
    uint n = subgroupBallotBitCount(subgroupBallot(true));
    o = vec4(float(n) * 0.25, gl_FragCoord.x / 64.0, 0.0, 1.0);
}
