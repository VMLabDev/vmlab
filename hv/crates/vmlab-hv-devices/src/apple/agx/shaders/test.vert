// The fixed test shader of card GZ5 (GS1-GPU.md, P3): one triangle that
// covers the whole framebuffer. Compiled with
// `glslangValidator -V --target-env vulkan1.3 test.vert -o test.vert.spv`.
#version 450

void main() {
    vec2 corner = vec2(float((gl_VertexIndex << 1) & 2), float(gl_VertexIndex & 2));
    gl_Position = vec4(corner * 2.0 - 1.0, 0.0, 1.0);
}
