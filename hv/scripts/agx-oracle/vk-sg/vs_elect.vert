#version 450
#extension GL_KHR_shader_subgroup_basic : require
// GZ28x (GD26): `elect` in a vertex program, straight into the z of the
// position and in a branch that the odd vertices take into its w.
void main() {
    vec2 p = vec2(float(gl_VertexIndex & 1), float(gl_VertexIndex >> 1));
    float z = subgroupElect() ? 0.5 : 0.25;
    float w = 1.0;
    if ((gl_VertexIndex & 1) == 1)
        w = subgroupElect() ? 2.0 : 4.0;
    gl_Position = vec4(p * 2.0 - 1.0, z, w);
}
