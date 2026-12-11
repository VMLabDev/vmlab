#version 450
#extension GL_KHR_shader_subgroup_arithmetic : require
// GZ28x2 (GD26), the reductions in a vertex program.
void main() {
    int v = gl_VertexIndex;
    gl_Position = vec4(float(subgroupAdd(v + 5)), float(subgroupMin(v - 2)),
                       subgroupMul(float(v) + 1.5), float(subgroupOr(uint(v) << 3)));
}
