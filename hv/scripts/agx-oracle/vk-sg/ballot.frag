#version 450
#extension GL_KHR_shader_subgroup_ballot : require
#extension GL_KHR_shader_subgroup_vote : require
// GZ28x2 (GD26), the rows of ballot, icmp_ballot and fcmp_ballot: a ballot
// of an integer condition, the two votes and a ballot of a float
// condition, each of a condition that differs by pixel.
layout(location = 0) out vec4 o;
void main() {
    uint x = uint(gl_FragCoord.x);
    uint y = uint(gl_FragCoord.y);
    uvec4 b = subgroupBallot((x & 1u) == 1u);
    bool all_ = subgroupAll((y & 1u) == 1u);
    bool any_ = subgroupAny(x > 20u);
    uvec4 f = subgroupBallot(gl_FragCoord.y > 10.0);
    o = vec4(float(b.x), float(uint(all_)), float(uint(any_)), float(f.x));
}
