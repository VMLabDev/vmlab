#version 450
#extension GL_KHR_shader_subgroup_arithmetic : require
// GZ28x2 (GD26), the row of simd with prefix: exclusive and inclusive
// scans of operands that differ by pixel.
layout(location = 0) out vec4 o;
void main() {
    uint x = uint(gl_FragCoord.x);
    uint y = uint(gl_FragCoord.y);
    o = vec4(float(subgroupExclusiveAdd(x + 1u)), float(subgroupInclusiveAdd(y)),
             float(subgroupExclusiveMin(x) >> 16), subgroupExclusiveMul(gl_FragCoord.y));
}
