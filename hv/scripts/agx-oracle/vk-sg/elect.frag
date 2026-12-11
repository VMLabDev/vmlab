#version 450
#extension GL_KHR_shader_subgroup_basic : require
// GZ28x (GD26): `elect`, which Mesa writes as
// active_thread_index_in_simdgroup == 0, in a fragment program, straight
// and in a branch that half of the pixels take.
layout(location = 0) out vec4 o;
void main() {
    float e = subgroupElect() ? 1.0 : 0.25;
    float f = 0.0;
    if ((int(gl_FragCoord.x) & 1) == 1)
        f = subgroupElect() ? 0.75 : 0.5;
    o = vec4(e, f, 0.0, 1.0);
}
