#version 450
// The vertex shader of every pipeline of vk_sample.c: a quad from the
// vertex index, no inputs.
void main() {
    vec2 p = vec2(float(gl_VertexIndex & 1), float(gl_VertexIndex >> 1));
    gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}
