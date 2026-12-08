#version 450
// The vertex shader of gs3-vk (asahi GZ22, ours): the position from the
// vertex buffer, as gz7-tri's.
layout(location = 0) in vec2 pos;
void main() { gl_Position = vec4(pos, 0.0, 1.0); }
