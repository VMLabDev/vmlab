// The vertex shader of the background program of a layered render pass
// (card GZ26b2b): the triangle of test.vert over the framebuffer, once for
// each layer, the instance's layer. Compiled with
// `glslangValidator -V --target-env vulkan1.3 layered.vert -o layered.vert.spv`.
#version 450
#extension GL_ARB_shader_viewport_layer_array : require

void main() {
    vec2 corner = vec2(float((gl_VertexIndex << 1) & 2), float(gl_VertexIndex & 2));
    gl_Position = vec4(corner * 2.0 - 1.0, 0.0, 1.0);
    gl_Layer = gl_InstanceIndex;
}
