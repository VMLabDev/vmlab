#version 450
#extension GL_KHR_shader_subgroup_ballot : require
#extension GL_KHR_shader_subgroup_shuffle : require
// GZ28x2 (GD26), the row of shuffle: a shuffle by an index that differs by
// pixel, the first invocation, a broadcast and a shuffle by XOR, which
// Mesa writes as the plain shuffle.
layout(location = 0) out vec4 o;
void main() {
    uint x = uint(gl_FragCoord.x);
    uint y = uint(gl_FragCoord.y);
    o = vec4(float(subgroupShuffle(x * 2u, y & 31u)), float(subgroupBroadcastFirst(x + y)),
             float(subgroupBroadcast(y * 5u, 3u)), float(subgroupShuffleXor(x + 9u, 1u)));
}
