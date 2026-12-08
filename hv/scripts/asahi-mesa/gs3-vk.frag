#version 450
// The fragment shader of gs3-vk (asahi GZ22, ours): one colour, from a push
// constant, as gz7-tri's uniform.
layout(push_constant) uniform Colour { vec4 colour; } pc;
layout(location = 0) out vec4 out_colour;
void main() { out_colour = pc.colour; }
