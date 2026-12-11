#version 450
#extension GL_KHR_shader_subgroup_arithmetic : require
// GZ28x2 (GD26), the scans in a vertex program.
void main() {
    int v = gl_VertexIndex;
    gl_Position = vec4(float(subgroupExclusiveAdd(v + 1)), float(subgroupInclusiveMax(v * 2)),
                       float(subgroupExclusiveMax(v) == -2147483648), subgroupExclusiveAdd(float(v)));
}
