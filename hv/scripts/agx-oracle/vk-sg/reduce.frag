#version 450
#extension GL_KHR_shader_subgroup_arithmetic : require
// GZ28x2 (GD26), the row of simd without prefix: reductions of operands
// that differ by pixel, integer and float.
layout(location = 0) out vec4 o;
void main() {
    uint x = uint(gl_FragCoord.x);
    uint y = uint(gl_FragCoord.y);
    o = vec4(float(subgroupAdd(x)), float(subgroupMax(y)), subgroupMin(gl_FragCoord.x),
             float(subgroupXor(x * 3u)));
}
