#version 460
#ifdef LAYER
#extension GL_ARB_shader_viewport_layer_array : require
#endif
// GZ21: a triangle over the whole target. LAYER sends instance n to layer n
// (GH14, shaderOutputLayer).
layout(location = 0) flat out int inst;
void main() {
    vec2 p = vec2((gl_VertexIndex << 1) & 2, gl_VertexIndex & 2);
    gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
    inst = gl_InstanceIndex;
#ifdef LAYER
    gl_Layer = gl_InstanceIndex;
#endif
}
